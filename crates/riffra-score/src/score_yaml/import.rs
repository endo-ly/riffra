//! Score YAML to canonical production state.
//!
//! A Score document is read once, compiled with Riffra analysis, resolved
//! against the VST3 plugin catalog and Sonalloy inspection, and
//! only then converted into canonical production state. Rebuilding a linked
//! Project reuses tracks, devices, and instrument snapshots whose sources did
//! not change.

use super::plugin_source::{ResolveField, UnresolvedPlugins};
use super::{parameters, plugin_source};
use crate::score::{self, MusicalEvent, ScoreLane, ScorePlan, syntax};
use riffra_api::output::{
    ScoreAudioClipInspection, ScoreAutomationInspection, ScoreBusInspection, ScoreChordInspection,
    ScoreDiagnostic, ScoreDiagnosticSeverity, ScoreEffectInspection, ScoreInspection,
    ScoreInstrumentInspection, ScoreInstrumentKind, ScoreKitInspection, ScoreLaneInspection,
    ScoreSectionInspection, ScoreSendInspection, ScoreSidechainInspection, ScoreSummary,
    ScoreTrackInspection, ScoreValidation,
};
use riffra_api::params::ProjectImportScoreParams;
use riffra_catalog::instrument::{BuiltInInstrumentCatalog, UserInstrumentStore};
use riffra_catalog::plugins::validation::{DisplayRequest, ParameterDescription};
use riffra_core::*;
use riffra_host::LibraryDb;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read as _;
use std::path::{Path, PathBuf};

#[derive(Debug, thiserror::Error)]
#[error("{message}")]
pub struct ImportError {
    pub message: String,
    pub details: Value,
}

impl From<String> for ImportError {
    fn from(message: String) -> Self {
        Self {
            message,
            details: Value::Null,
        }
    }
}

impl From<DomainError> for ImportError {
    fn from(error: DomainError) -> Self {
        Self::from(error.to_string())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Fingerprint {
    bytes: u64,
    digest: [u8; 32],
}

pub(super) type Dependencies = BTreeMap<PathBuf, Fingerprint>;

pub(super) fn fingerprint(path: &Path) -> Result<Fingerprint, String> {
    let mut file =
        std::fs::File::open(path).map_err(|error| format!("{}: {error}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];
    let mut bytes = 0_u64;
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|error| format!("{}: {error}", path.display()))?;
        if read == 0 {
            break;
        }
        bytes += read as u64;
        hasher.update(&buffer[..read]);
    }
    Ok(Fingerprint {
        bytes,
        digest: hasher.finalize().into(),
    })
}

pub(super) fn record_dependency(
    dependencies: &mut Dependencies,
    path: &Path,
) -> Result<(), String> {
    let canonical =
        std::fs::canonicalize(path).map_err(|error| format!("{}: {error}", path.display()))?;
    let value = match dependencies.get(&canonical) {
        Some(value) => value.clone(),
        None => fingerprint(&canonical)?,
    };
    dependencies.insert(canonical.clone(), value.clone());
    if path != canonical {
        dependencies.insert(path.to_path_buf(), value);
    }
    Ok(())
}

/// A built-in source a Score instrument resolves to.
#[derive(Clone)]
struct BuiltIn {
    preset_id: String,
    definition_json: String,
}

/// A resolved Score instrument source.
#[derive(Clone)]
struct Source {
    definition: PathBuf,
    name: String,
    report: Value,
    built_in: Option<BuiltIn>,
}

/// The resolved catalog identity and physical parameters of one native effect.
struct NativeEffectResolution {
    effect_type: riffra_core::InternalEffectType,
    params: BTreeMap<String, riffra_core::InternalParamValue>,
}

/// A production source or effect resolved from the plugin catalog or the
/// native effect catalog.
enum ResolvedProduction {
    Source {
        plugin: plugin_source::ResolvedPlugin,
        velocity: Option<Vec<(u8, u8)>>,
    },
    Vst3Effect {
        plugin: plugin_source::ResolvedPlugin,
        bypassed: bool,
    },
    NativeEffect {
        effect_type: riffra_core::InternalEffectType,
        params: BTreeMap<String, riffra_core::InternalParamValue>,
    },
}

impl ResolvedProduction {
    fn plugin(&self) -> Option<&plugin_source::ResolvedPlugin> {
        match self {
            Self::Source { plugin, .. } | Self::Vst3Effect { plugin, .. } => Some(plugin),
            Self::NativeEffect { .. } => None,
        }
    }

    fn velocity(&self) -> Option<&[(u8, u8)]> {
        match self {
            Self::Source { velocity, .. } => velocity.as_deref(),
            Self::Vst3Effect { .. } | Self::NativeEffect { .. } => None,
        }
    }

    fn plugin_mut(&mut self) -> Option<&mut plugin_source::ResolvedPlugin> {
        match self {
            Self::Source { plugin, .. } | Self::Vst3Effect { plugin, .. } => Some(plugin),
            Self::NativeEffect { .. } => None,
        }
    }
}

type ResolvedProductionMap = BTreeMap<String, ResolvedProduction>;
type ScoreAutomationResolutionMap = BTreeMap<usize, ScoreAutomationResolution>;

/// One validated Score file with every instrument source resolved.
struct ScoreDocument {
    path: PathBuf,
    yaml: String,
    plan: ScorePlan,
    bindings: BTreeMap<String, PathBuf>,
    sources: BTreeMap<String, Source>,
    production: ResolvedProductionMap,
    automation: ScoreAutomationResolutionMap,
    production_inputs: BTreeMap<String, ScoreProductionInput>,
    /// Automation declarations whose plugin parameter belongs to an unresolved plugin.
    unresolved_automation: BTreeSet<usize>,
    /// Warnings naming what the unresolved plugins leave open.
    unresolved_diagnostics: Vec<ScoreDiagnostic>,
    dependencies: Dependencies,
}

fn is_production_instrument(plan: &ScorePlan, id: &str) -> bool {
    plan.production_sources.contains_key(id)
        || plan.kit_members.contains_key(id)
        || plan.audio_instruments.contains(id)
}

fn has_builtin_source(spec: &Value) -> bool {
    spec.get("preset").is_some()
        || spec.get("definition").is_some()
        || spec.get("external").is_some()
}

pub(super) fn local_input_path(base: &Path, input: &str) -> Result<PathBuf, String> {
    let path = Path::new(input);
    if path.components().any(|part| {
        !matches!(
            part,
            std::path::Component::Normal(_) | std::path::Component::CurDir
        )
    }) {
        return Err(format!(
            "input path must be relative to the score directory: {input}"
        ));
    }
    let root = std::fs::canonicalize(base).map_err(|error| error.to_string())?;
    let resolved =
        std::fs::canonicalize(root.join(path)).map_err(|error| format!("{input}: {error}"))?;
    if !resolved.starts_with(&root) {
        return Err(format!("input path escapes the score directory: {input}"));
    }
    Ok(resolved)
}

fn validate_audio(
    plan: &ScorePlan,
    base: &Path,
    dependencies: &mut Dependencies,
) -> Result<(), ImportError> {
    use num_traits::ToPrimitive;
    for (section, clips) in &plan.audio_clips {
        for (index, clip) in clips.iter().enumerate() {
            let field = format!("sections.{section}.audio_clips[{index}]");
            let fail = |message: String| ImportError {
                details: plan.source_detail(&field, &message),
                message,
            };
            let path = local_input_path(base, &clip.file).map_err(fail)?;
            record_dependency(dependencies, &path).map_err(fail)?;
            let (rate, total) = riffra_host::read_wav_metadata(&path)
                .map_err(|error| fail(format!("{}: {error}", path.display())))?;
            let frames = |seconds: f64| (seconds * f64::from(rate)).round().to_u64();
            let start = frames(clip.offset_seconds)
                .ok_or_else(|| fail("audio offset exceeds supported frame range".to_owned()))?;
            let duration = match clip.duration_seconds {
                Some(seconds) => frames(seconds).ok_or_else(|| {
                    fail("audio duration exceeds supported frame range".to_owned())
                })?,
                None => total.saturating_sub(start),
            };
            if duration == 0 || start.checked_add(duration).is_none_or(|end| end > total) {
                return Err(fail(
                    "audio clip range is outside the source file".to_owned(),
                ));
            }
            if [clip.fade_in_seconds, clip.fade_out_seconds]
                .into_iter()
                .any(|seconds| frames(seconds).is_none_or(|fade| fade > duration))
            {
                return Err(fail("audio clip fade exceeds its duration".to_owned()));
            }
        }
    }
    Ok(())
}

/// One production use while its parameters and automation are still pending.
struct PendingUse {
    production: ResolvedProduction,
    spec: score::production::Vst3Spec,
    displays: Vec<DisplayRequest>,
    needs_probe: bool,
    has_automation: bool,
    previous_plugin: Option<Vst3Plugin>,
}

impl PendingUse {
    fn base_plugin(&self) -> &Vst3Plugin {
        &self
            .production
            .plugin()
            .expect("pending uses resolve a VST3 plugin")
            .plugin
    }

    fn base_key(&self) -> Result<String, String> {
        serde_json::to_string(self.base_plugin()).map_err(|error| error.to_string())
    }
}

/// One automation lane whose plugin parameter is resolved after the probe.
struct PendingAutomation {
    use_key: String,
    parameter: String,
    interpolation: score::production::mix::Interpolation,
    points: Vec<score::production::ParameterValue>,
    requests: Vec<Option<usize>>,
}

fn effect_field(plan: &ScorePlan, effect: &score::production::mix::EffectRef) -> Option<String> {
    use score::production::mix::Owner;
    let index = match &effect.owner {
        Owner::Instrument(id) => plan
            .production_effects
            .get(id)?
            .iter()
            .position(|item| item.id == effect.id)?,
        Owner::Kit(id) => plan
            .kits
            .get(id)?
            .effects
            .iter()
            .position(|item| item.id == effect.id)?,
        Owner::Bus(id) => plan
            .mix
            .as_ref()?
            .buses
            .get(id)?
            .effects
            .iter()
            .position(|item| item.id == effect.id)?,
        Owner::Master => plan
            .mix
            .as_ref()?
            .master_effects
            .iter()
            .position(|item| item.id == effect.id)?,
    };
    Some(match &effect.owner {
        Owner::Instrument(id) => format!("instruments.{id}.effects[{index}]"),
        Owner::Kit(id) => format!("kits.{id}.effects[{index}]"),
        Owner::Bus(id) => format!("mix.buses.{id}.effects[{index}]"),
        Owner::Master => format!("mix.master.effects[{index}]"),
    })
}

fn automation_use_key(
    plan: &ScorePlan,
    target: &score::production::mix::AutomationTarget,
) -> Option<String> {
    match target {
        score::production::mix::AutomationTarget::Effect { effect, .. } => {
            effect_field(plan, effect)
        }
        score::production::mix::AutomationTarget::Source { instrument, .. } => {
            Some(format!("instruments.{instrument}.source"))
        }
        _ => None,
    }
}

fn previous_source_plugin<'a>(
    session: &'a CreativeSession,
    score_key: &str,
) -> Option<&'a Vst3Plugin> {
    session
        .arrangement
        .tracks
        .iter()
        .find(|track| track.score_instrument.as_deref() == Some(score_key))
        .and_then(|track| track.instrument.as_ref())
        .and_then(TrackInstrument::as_vst3)
}

fn previous_effect_plugin<'a>(
    session: &'a CreativeSession,
    device_id: &DeviceId,
) -> Option<&'a Vst3Plugin> {
    session
        .arrangement
        .effect_device(device_id)
        .and_then(EffectDevice::as_vst3)
}

fn parameter_value_json(value: &score::production::ParameterValue) -> Value {
    match value {
        score::production::ParameterValue::Number(value) => json!({"normalized": value}),
        score::production::ParameterValue::Text(value) => json!({"display": value}),
        score::production::ParameterValue::Bool(value) => json!({"boolean": value}),
    }
}

fn plugin_state_fingerprint(plugin: &Vst3Plugin) -> String {
    let digest = Sha256::digest(serde_json::to_vec(plugin).expect("plugin state serializes"));
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn production_input_fingerprint(
    spec: &score::production::Vst3Spec,
    plugin: &Vst3Plugin,
    entry: &riffra_api::output::PluginEntry,
    automations: &[&PendingAutomation],
) -> String {
    let params = spec
        .params
        .iter()
        .map(|(name, value)| (name.clone(), parameter_value_json(value)))
        .collect::<BTreeMap<_, _>>();
    let automations = automations
        .iter()
        .map(|automation| {
            json!({
                "parameter": automation.parameter,
                "interpolation": format!("{:?}", automation.interpolation),
                "points": automation.points.iter().map(parameter_value_json).collect::<Vec<_>>(),
            })
        })
        .collect::<Vec<_>>();
    let payload = json!({
        "plugin": spec.plugin,
        "identifier": spec.identifier,
        "resolvedIdentifier": entry.identifier,
        "version": entry.version,
        "modifiedAt": entry.modified_at_ms,
        "path": entry.path,
        "state": plugin.state_data,
        "parameterValues": plugin.parameter_values,
        "params": params,
        "automation": automations,
    });
    let digest = Sha256::digest(serde_json::to_vec(&payload).expect("fingerprint serializes"));
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Resolves the points of one automation lane that targets a native effect.
///
/// A native effect has no plugin to probe: its parameter contract is the
/// catalog, and the Score's physical values are normalized here.
fn native_automation(
    plan: &ScorePlan,
    lane: &score::production::mix::Automation,
    index: usize,
    effect_type: InternalEffectType,
) -> Result<ScoreAutomationResolution, ImportError> {
    let path = format!("mix.automation[{index}]");
    let fail = |path: String, message: String| ImportError {
        details: plan.source_detail(&path, &message),
        message,
    };
    let parameter_id = automation_parameter(lane, index, plan)?;
    let spec = InternalEffectCatalog::spec(effect_type);
    let parameter = spec.parameter(&parameter_id).ok_or_else(|| {
        fail(
            format!("{path}.target.parameter"),
            spec.unknown_parameter(&parameter_id),
        )
    })?;
    if !parameter.automatable {
        return Err(fail(
            format!("{path}.target.parameter"),
            format!("native effect parameter '{parameter_id}' is not automatable"),
        ));
    }
    if parameter.unit.is_discrete()
        && lane.interpolation != score::production::mix::Interpolation::Step
    {
        return Err(fail(
            format!("{path}.interpolation"),
            format!("native effect parameter '{parameter_id}' requires step interpolation"),
        ));
    }
    let mut values = Vec::with_capacity(lane.points.len());
    for (point_index, point) in lane.points.iter().enumerate() {
        let point_path = format!("{path}.points[{point_index}].value");
        let value = match parameter.unit {
            ParameterUnit::Bool => match &point.value {
                score::production::ParameterValue::Bool(flag) => InternalParamValue::Bool(*flag),
                _ => {
                    return Err(fail(
                        point_path,
                        format!("native effect parameter '{parameter_id}' requires a boolean"),
                    ));
                }
            },
            ParameterUnit::Discrete => {
                let label = match &point.value {
                    score::production::ParameterValue::Text(label) => label.clone(),
                    score::production::ParameterValue::Number(number) if number.fract() == 0.0 => {
                        score::production::discrete_label(*number)
                    }
                    _ => {
                        return Err(fail(
                            point_path,
                            format!(
                                "native effect parameter '{parameter_id}' requires one of the registered labels"
                            ),
                        ));
                    }
                };
                if parameter.choice_index(&label).is_none() {
                    return Err(fail(
                        point_path,
                        format!("native effect parameter '{parameter_id}' has no choice '{label}'"),
                    ));
                }
                InternalParamValue::Choice(label)
            }
            _ => match &point.value {
                score::production::ParameterValue::Number(number) => {
                    if !number.is_finite()
                        || !(parameter.minimum..=parameter.maximum).contains(number)
                    {
                        return Err(fail(
                            point_path,
                            format!(
                                "native effect parameter '{parameter_id}' requires a number in {}..={}",
                                parameter.minimum, parameter.maximum
                            ),
                        ));
                    }
                    InternalParamValue::Number(*number)
                }
                _ => {
                    return Err(fail(
                        point_path,
                        format!("native effect parameter '{parameter_id}' requires a number"),
                    ));
                }
            },
        };
        values.push(parameter.to_normalized(&value).ok_or_else(|| {
            fail(
                point_path,
                format!("native effect parameter '{parameter_id}' has an unsupported value"),
            )
        })?);
    }
    Ok(ScoreAutomationResolution {
        parameter_id,
        values,
    })
}

/// Fingerprints the resolved inputs of one native effect for change detection.
fn native_effect_fingerprint(
    effect_type: InternalEffectType,
    params: &BTreeMap<String, InternalParamValue>,
    automation: &[ScoreAutomationResolution],
) -> String {
    let payload = json!({
        "type": effect_type,
        "params": params,
        "automation": automation,
    });
    let digest = Sha256::digest(serde_json::to_vec(&payload).expect("native effect serializes"));
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

struct PreviousUse {
    plugin: Vst3Plugin,
    automation: BTreeMap<usize, ScoreAutomationResolution>,
}

struct ProductionResolutionInput<'a> {
    plan: &'a ScorePlan,
    base: &'a Path,
    data_root: &'a Path,
    scanner: &'a Path,
    dependencies: &'a mut Dependencies,
    previous: Option<&'a CreativeSession>,
    unresolved: UnresolvedPlugins,
}

struct ProductionResolution {
    production: ResolvedProductionMap,
    automation: ScoreAutomationResolutionMap,
    inputs: BTreeMap<String, ScoreProductionInput>,
    unresolved_automation: BTreeSet<usize>,
    unresolved_diagnostics: Vec<ScoreDiagnostic>,
}

/// Selects the plugin of every production use in one Score.
struct PluginResolver<'a> {
    plan: &'a ScorePlan,
    base: &'a Path,
    data_root: &'a Path,
    dependencies: &'a mut Dependencies,
    unresolved: UnresolvedPlugins,
    diagnostics: Vec<ScoreDiagnostic>,
}

impl PluginResolver<'_> {
    fn resolve(
        &mut self,
        field: &str,
        vst3: &score::production::Vst3Spec,
        role: riffra_api::output::PluginRole,
    ) -> Result<plugin_source::ResolvedPlugin, ImportError> {
        plugin_source::resolve_plugin(self.data_root, self.base, vst3, role, self.dependencies)
            .or_else(|error| {
                let path = format!("{field}.vst3.{}", error.field.name());
                match (self.unresolved, error.field) {
                    (UnresolvedPlugins::Report, ResolveField::Plugin) => {
                        self.diagnostics
                            .push(warning(self.plan, path, error.message));
                        Ok(plugin_source::ResolvedPlugin::unresolved(vst3))
                    }
                    (UnresolvedPlugins::Reject, _)
                    | (UnresolvedPlugins::Report, ResolveField::State | ResolveField::Patch) => {
                        Err(ImportError {
                            details: self.plan.source_detail(&path, &error.message),
                            message: error.message,
                        })
                    }
                }
            })
    }
}

fn resolve_production(
    input: ProductionResolutionInput<'_>,
    describe: &impl Fn(&Path, &Vst3Plugin, &[DisplayRequest]) -> Result<ParameterDescription, String>,
) -> Result<ProductionResolution, ImportError> {
    let ProductionResolutionInput {
        plan,
        base,
        data_root,
        scanner,
        dependencies,
        previous,
        unresolved,
    } = input;
    let mut plugins = PluginResolver {
        plan,
        base,
        data_root,
        dependencies,
        unresolved,
        diagnostics: Vec::new(),
    };
    let mut uses = BTreeMap::<String, PendingUse>::new();
    let mut unresolved_uses = ResolvedProductionMap::new();
    let mut insert_source = |field: String,
                             source: &score::production::SourceSpec,
                             score_key: String|
     -> Result<(), ImportError> {
        let spec = source.vst3.clone();
        let plugin = plugins.resolve(&field, &spec, riffra_api::output::PluginRole::Instrument)?;
        let unresolved = plugin.entry.is_none();
        let production = ResolvedProduction::Source {
            plugin,
            velocity: source.velocity.clone(),
        };
        if unresolved {
            unresolved_uses.insert(field, production);
            return Ok(());
        }
        let displays =
            parameters::display_requests(&spec.params).map_err(|message| ImportError {
                details: plan.source_detail(&field, &message),
                message,
            })?;
        uses.insert(
            field,
            PendingUse {
                production,
                displays,
                needs_probe: !spec.params.is_empty(),
                has_automation: false,
                previous_plugin: previous
                    .and_then(|session| previous_source_plugin(session, &score_key))
                    .cloned(),
                spec,
            },
        );
        Ok(())
    };
    for (id, source) in &plan.production_sources {
        insert_source(format!("instruments.{id}.source"), source, id.clone())?;
    }
    for (id, kit) in &plan.kits {
        insert_source(
            format!("kits.{id}.source"),
            &kit.source,
            format!("kit:{id}"),
        )?;
    }
    let mut native_effects = BTreeMap::<String, NativeEffectResolution>::new();
    let mut insert_effects = |field: String,
                              owner: &str,
                              effects: &[score::production::EffectSpec]|
     -> Result<(), ImportError> {
        for (index, effect) in effects.iter().enumerate() {
            let path = format!("{field}[{index}]");
            let bypassed = effect.bypassed.unwrap_or(false);
            let vst3 = match &effect.source {
                score::production::EffectSource::Vst3(vst3) => vst3,
                score::production::EffectSource::Native(native) => {
                    native_effects.insert(
                        path,
                        NativeEffectResolution {
                            effect_type: native.effect_type,
                            params: native.params.clone(),
                        },
                    );
                    continue;
                }
            };
            let plugin = plugins.resolve(&path, vst3, riffra_api::output::PluginRole::Effect)?;
            let unresolved = plugin.entry.is_none();
            let production = ResolvedProduction::Vst3Effect { plugin, bypassed };
            if unresolved {
                unresolved_uses.insert(path, production);
                continue;
            }
            let device_id = effect_device_id(owner, &effect.id)?;
            let previous_plugin = previous
                .and_then(|session| previous_effect_plugin(session, &device_id))
                .cloned();
            uses.insert(
                path.clone(),
                PendingUse {
                    production,
                    displays: parameters::display_requests(&vst3.params).map_err(|message| {
                        ImportError {
                            details: plan.source_detail(&path, &message),
                            message,
                        }
                    })?,
                    needs_probe: !vst3.params.is_empty(),
                    has_automation: false,
                    previous_plugin,
                    spec: vst3.clone(),
                },
            );
        }
        Ok(())
    };
    for (id, effects) in &plan.production_effects {
        insert_effects(
            format!("instruments.{id}.effects"),
            &owner_instrument(id),
            effects,
        )?;
    }
    for (id, kit) in &plan.kits {
        insert_effects(format!("kits.{id}.effects"), &owner_kit(id), &kit.effects)?;
    }
    if let Some(mix) = &plan.mix {
        for (id, bus) in &mix.buses {
            insert_effects(
                format!("mix.buses.{id}.effects"),
                &owner_bus(id),
                &bus.effects,
            )?;
        }
        insert_effects(
            "mix.master.effects".to_owned(),
            "master",
            &mix.master_effects,
        )?;
    }
    let mut unresolved_diagnostics = plugins.diagnostics;
    let mut unresolved_automation = BTreeSet::new();
    let mut automations = BTreeMap::<usize, PendingAutomation>::new();
    let mut native_automations = BTreeMap::<usize, (String, ScoreAutomationResolution)>::new();
    if let Some(mix) = &plan.mix {
        for (index, lane) in mix.automation.iter().enumerate() {
            if !matches!(
                lane.target,
                score::production::mix::AutomationTarget::Effect { .. }
                    | score::production::mix::AutomationTarget::Source { .. }
            ) {
                continue;
            }
            let Some(use_key) = automation_use_key(plan, &lane.target) else {
                let message = "plugin automation target was not resolved".to_owned();
                return Err(ImportError {
                    details: plan.source_detail(&format!("mix.automation[{index}]"), &message),
                    message,
                });
            };
            if let Some(native) = native_effects.get(&use_key) {
                let resolution = native_automation(plan, lane, index, native.effect_type)?;
                native_automations.insert(index, (use_key, resolution));
                continue;
            }
            let parameter = automation_parameter(lane, index, plan)?;
            if let Some(plugin) = unresolved_uses
                .get(&use_key)
                .and_then(ResolvedProduction::plugin)
            {
                unresolved_diagnostics.push(warning(
                    plan,
                    format!("mix.automation[{index}]"),
                    format!(
                        "automation of {parameter:?} is left out because plugin {:?} is unresolved",
                        plugin.name
                    ),
                ));
                unresolved_automation.insert(index);
                continue;
            }
            let Some(pending) = uses.get_mut(&use_key) else {
                let message = format!("automation target {use_key} was not resolved");
                return Err(ImportError {
                    details: plan.source_detail("mix.automation", &message),
                    message,
                });
            };
            pending.needs_probe = true;
            pending.has_automation = true;
            let mut requests = Vec::with_capacity(lane.points.len());
            for point in &lane.points {
                requests.push(match &point.value {
                    score::production::ParameterValue::Number(_) => None,
                    score::production::ParameterValue::Text(display) => {
                        let (name, index) =
                            parameters::selector(&parameter).map_err(|message| ImportError {
                                details: plan.source_detail("mix.automation", &message),
                                message,
                            })?;
                        pending.displays.push(DisplayRequest {
                            name: name.into(),
                            index,
                            display: display.clone(),
                        });
                        Some(pending.displays.len() - 1)
                    }
                    score::production::ParameterValue::Bool(_) => {
                        let message = "VST3 parameters cannot take boolean values".to_owned();
                        return Err(ImportError {
                            details: plan
                                .source_detail(&format!("mix.automation[{index}]"), &message),
                            message,
                        });
                    }
                });
            }
            automations.insert(
                index,
                PendingAutomation {
                    use_key,
                    parameter,
                    interpolation: lane.interpolation,
                    points: lane
                        .points
                        .iter()
                        .map(|point| point.value.clone())
                        .collect(),
                    requests,
                },
            );
        }
    }
    if let Some(mix) = &plan.mix {
        let mut capabilities =
            BTreeMap::<String, riffra_api::output::DeviceSidechainCapability>::new();
        for (index, route) in mix.sidechain.iter().enumerate() {
            let path = format!("mix.sidechain[{index}].to");
            let field = effect_field(plan, &route.to).ok_or_else(|| ImportError {
                details: plan.source_detail(&path, "sidechain target was not resolved"),
                message: "sidechain target was not resolved".to_owned(),
            })?;
            if let Some(native) = native_effects.get(&field) {
                if !riffra_core::InternalEffectCatalog::supports_sidechain(native.effect_type) {
                    let message = "native effect does not accept a sidechain input".to_owned();
                    return Err(ImportError {
                        details: plan.source_detail(&path, &message),
                        message,
                    });
                }
                // A native effect declares its own sidechain capability.
                continue;
            }
            if unresolved_uses.contains_key(&field) {
                continue;
            }
            let Some(pending) = uses.get(&field) else {
                return Err(ImportError {
                    details: plan.source_detail(&path, "sidechain target was not resolved"),
                    message: "sidechain target was not resolved".to_owned(),
                });
            };
            let ResolvedProduction::Vst3Effect { plugin, .. } = &pending.production else {
                return Err(ImportError {
                    details: plan.source_detail(&path, "sidechain target is not an effect"),
                    message: "sidechain target is not an effect".to_owned(),
                });
            };
            let target_device = effect_device_id_for(&route.to)?;
            let previous_capability = previous
                .and_then(|session| previous_effect_plugin(session, &target_device))
                .is_some_and(|prior| {
                    prior.path == plugin.plugin.path && prior.state_data == plugin.plugin.state_data
                });
            if previous_capability
                && previous.is_some_and(|session| {
                    session
                        .arrangement
                        .mixer
                        .sidechain_sends
                        .iter()
                        .any(|send| send.target_device_id == target_device)
                })
            {
                continue;
            }
            let plugin_path = plugin.plugin.path.clone();
            let capability = if let Some(capability) = capabilities.get(&plugin_path) {
                capability.clone()
            } else {
                let capability = riffra_catalog::plugins::validation::probe_sidechain_capability(
                    scanner,
                    Path::new(&plugin_path),
                )
                .map_err(|message| ImportError {
                    details: plan.source_detail(&path, &message),
                    message,
                })?;
                capabilities.insert(plugin_path.clone(), capability.clone());
                capability
            };
            if !capability.available {
                let message = capability
                    .reason
                    .unwrap_or_else(|| "plugin has no auxiliary sidechain input".to_owned());
                return Err(ImportError {
                    details: plan.source_detail(&path, &message),
                    message,
                });
            }
        }
    }
    let vst3_fingerprints = uses
        .iter()
        .map(|(key, pending)| {
            let automations = automations
                .values()
                .filter(|automation| automation.use_key == *key)
                .collect::<Vec<_>>();
            (
                key.clone(),
                production_input_fingerprint(
                    &pending.spec,
                    pending.base_plugin(),
                    pending
                        .production
                        .plugin()
                        .and_then(|plugin| plugin.entry.as_ref())
                        .expect("pending uses resolve a catalog entry"),
                    &automations,
                ),
            )
        })
        .collect::<BTreeMap<_, _>>();
    let mut reused = BTreeMap::<String, PreviousUse>::new();
    if let Some(previous) = previous
        && let Some(source) = previous.score_source.as_ref()
    {
        for (key, pending) in &uses {
            let Some(saved) = source.production_inputs.get(key) else {
                continue;
            };
            if !pending.needs_probe || Some(&saved.fingerprint) != vst3_fingerprints.get(key) {
                continue;
            }
            let Some(plugin) = &pending.previous_plugin else {
                continue;
            };
            if saved.state_fingerprint != plugin_state_fingerprint(plugin) {
                continue;
            }
            let indices = automations
                .iter()
                .filter(|(_, lane)| lane.use_key == *key)
                .map(|(index, _)| *index)
                .collect::<Vec<_>>();
            if indices.len() == saved.automation.len()
                && indices
                    .iter()
                    .zip(&saved.automation)
                    .all(|(index, resolution)| {
                        resolution.values.len() == automations[index].points.len()
                    })
            {
                reused.insert(
                    key.clone(),
                    PreviousUse {
                        plugin: plugin.clone(),
                        automation: indices
                            .into_iter()
                            .zip(saved.automation.iter().cloned())
                            .collect(),
                    },
                );
            }
        }
    }
    let mut groups = BTreeMap::<String, Vec<String>>::new();
    for (key, pending) in &uses {
        if !pending.needs_probe || reused.contains_key(key) {
            continue;
        }
        let base_key = pending.base_key().map_err(|error| ImportError {
            details: plan.source_detail(key, &error),
            message: error,
        })?;
        groups.entry(base_key).or_default().push(key.clone());
    }
    let mut values = BTreeMap::<String, Vst3Plugin>::new();
    let mut resolved_automation = BTreeMap::new();
    for keys in groups.into_values() {
        let mut displays = Vec::new();
        let mut ranges = BTreeMap::<String, (usize, usize)>::new();
        for key in &keys {
            let pending = &uses[key];
            let start = displays.len();
            displays.extend(pending.displays.iter().cloned());
            ranges.insert(key.clone(), (start, pending.displays.len()));
        }
        let base_plugin = uses[&keys[0]].base_plugin();
        let description =
            describe(scanner, base_plugin, &displays).map_err(|message| ImportError {
                details: plan.source_detail(&keys[0], &message),
                message,
            })?;
        for key in &keys {
            let pending = &uses[key];
            let (start, len) = ranges[key];
            let mut plugin = pending
                .production
                .plugin()
                .expect("pending uses resolve a VST3 plugin")
                .plugin
                .clone();
            let mut reconfigured = None;
            if !pending.spec.params.is_empty() {
                let mut probe = plugin.clone();
                let settled = parameters::settle(
                    &description,
                    &description.conversions[start..start + len],
                    &pending.spec.params,
                    |values| {
                        probe.parameter_values = values;
                        let next = describe(scanner, &probe, &pending.displays)?;
                        probe.state_data = next.state_data.clone().map(Into::into);
                        Ok(next)
                    },
                )
                .map_err(|message| ImportError {
                    details: plan.source_detail(key, &message),
                    message,
                })?;
                plugin.parameter_values = settled.values;
                reconfigured = settled.reconfigured;
            } else if pending.has_automation {
                plugin.parameter_values = description.parameter_values.clone();
            }
            // Automation targets the parameters the settled configuration exposes.
            let (exposed, conversions) = match &reconfigured {
                Some(settled) => {
                    plugin.state_data = settled.state_data.clone().map(Into::into);
                    (&settled.parameters, settled.conversions.as_slice())
                }
                None => (
                    &description.parameters,
                    &description.conversions[start..start + len],
                ),
            };
            values.insert(key.clone(), plugin);
            for (index, automation) in &automations {
                if automation.use_key != *key {
                    continue;
                }
                let parameter = parameters::find_parameter(exposed, &automation.parameter)
                    .map_err(|message| ImportError {
                        details: plan.source_detail(&format!("mix.automation[{index}]"), &message),
                        message,
                    })?;
                let parameter_id = parameter.parameter_id.clone().ok_or_else(|| {
                    let message = format!(
                        "plugin parameter {:?} has no stable identifier for automation",
                        parameter.name
                    );
                    ImportError {
                        details: plan.source_detail(&format!("mix.automation[{index}]"), &message),
                        message,
                    }
                })?;
                if !parameter.automatable {
                    let message =
                        format!("plugin parameter {:?} is not automatable", parameter.name);
                    return Err(ImportError {
                        details: plan.source_detail(&format!("mix.automation[{index}]"), &message),
                        message,
                    });
                }
                if parameter.discrete
                    && automation.interpolation != score::production::mix::Interpolation::Step
                {
                    let message = format!(
                        "plugin parameter {:?} is discrete and requires step interpolation",
                        parameter.name
                    );
                    return Err(ImportError {
                        details: plan.source_detail(&format!("mix.automation[{index}]"), &message),
                        message,
                    });
                }
                let mut points = Vec::with_capacity(automation.points.len());
                for (point_index, point) in automation.points.iter().enumerate() {
                    points.push(match point {
                        score::production::ParameterValue::Number(value) => {
                            if !(0.0..=1.0).contains(value) {
                                let message = "expected normalized value 0..1".to_owned();
                                return Err(ImportError {
                                    details: plan.source_detail(
                                        &format!("mix.automation[{index}].points[{point_index}]"),
                                        &message,
                                    ),
                                    message,
                                });
                            }
                            *value
                        }
                        score::production::ParameterValue::Text(display) => {
                            let request = automation.requests[point_index]
                                .expect("display values have a request");
                            f64::from(
                                parameters::automation_value(
                                    parameter,
                                    conversions,
                                    request,
                                    display.as_str(),
                                )
                                .map_err(|message| {
                                    ImportError {
                                        details: plan.source_detail(
                                            &format!(
                                                "mix.automation[{index}].points[{point_index}]"
                                            ),
                                            &message,
                                        ),
                                        message,
                                    }
                                })?,
                            )
                        }
                        score::production::ParameterValue::Bool(_) => {
                            let message = "VST3 parameters cannot take boolean values".to_owned();
                            return Err(ImportError {
                                details: plan.source_detail(
                                    &format!("mix.automation[{index}].points[{point_index}]"),
                                    &message,
                                ),
                                message,
                            });
                        }
                    });
                }
                resolved_automation.insert(
                    *index,
                    ScoreAutomationResolution {
                        parameter_id,
                        values: points,
                    },
                );
            }
        }
    }
    for (key, mut previous) in reused {
        previous.plugin.path = uses[&key]
            .production
            .plugin()
            .expect("pending uses resolve a VST3 plugin")
            .plugin
            .path
            .clone();
        values.insert(key, previous.plugin);
        resolved_automation.extend(previous.automation);
    }
    for (index, (_, resolution)) in native_automations.iter() {
        resolved_automation.insert(*index, resolution.clone());
    }
    let mut production_inputs = vst3_fingerprints
        .into_iter()
        .map(|(key, fingerprint)| {
            let automation = automations
                .iter()
                .filter(|(_, lane)| lane.use_key == key)
                .map(|(index, _)| resolved_automation[index].clone())
                .collect();
            let saved = ScoreProductionInput {
                fingerprint,
                state_fingerprint: plugin_state_fingerprint(
                    values.get(&key).unwrap_or_else(|| uses[&key].base_plugin()),
                ),
                automation,
            };
            (key, saved)
        })
        .collect::<BTreeMap<_, _>>();
    for (key, native) in &native_effects {
        let automation = native_automations
            .values()
            .filter(|(lane_key, _)| lane_key == key)
            .map(|(_, resolution)| resolution.clone())
            .collect::<Vec<_>>();
        let fingerprint =
            native_effect_fingerprint(native.effect_type, &native.params, &automation);
        production_inputs.insert(
            key.clone(),
            ScoreProductionInput {
                fingerprint: fingerprint.clone(),
                state_fingerprint: fingerprint,
                automation,
            },
        );
    }
    let mut production = native_effects
        .into_iter()
        .map(|(key, native)| {
            (
                key,
                ResolvedProduction::NativeEffect {
                    effect_type: native.effect_type,
                    params: native.params,
                },
            )
        })
        .collect::<ResolvedProductionMap>();
    production.extend(unresolved_uses);
    for (key, pending) in uses {
        let mut production_value = pending.production;
        if let Some(plugin) = values.remove(&key) {
            production_value
                .plugin_mut()
                .expect("pending uses resolve a VST3 plugin")
                .plugin = plugin;
        }
        production.insert(key, production_value);
    }
    Ok(ProductionResolution {
        production,
        automation: resolved_automation,
        inputs: production_inputs,
        unresolved_automation,
        unresolved_diagnostics,
    })
}

fn automation_parameter(
    lane: &score::production::mix::Automation,
    index: usize,
    plan: &ScorePlan,
) -> Result<String, ImportError> {
    let path = format!("mix.automation[{index}]");
    match &lane.target {
        score::production::mix::AutomationTarget::Effect { parameter, .. }
        | score::production::mix::AutomationTarget::Source { parameter, .. } => {
            Ok(parameter.clone())
        }
        _ => {
            let message = "automation target has no plugin parameter".to_owned();
            Err(ImportError {
                details: plan.source_detail(&path, &message),
                message,
            })
        }
    }
}

/// A canonical Session candidate and the snapshots it staged.
pub struct ScoreOutcome {
    pub session: CreativeSession,
    /// Whether the Score body differs from the Project's stored body.
    pub yaml_changed: bool,
    /// Whether the Score-owned performance differs from the Project.
    pub changed: bool,
    /// Whether the linked file path or external instrument bindings differ.
    pub link_changed: bool,
    /// Whether the resolved plugin inputs differ from the accepted fingerprint.
    pub inputs_changed: bool,
    /// Warnings produced while resolving the Score.
    pub diagnostics: Vec<ScoreDiagnostic>,
    dependencies: Dependencies,
    staged: StagedResources,
}

impl ScoreOutcome {
    /// Returns whether accepting this Score changes anything the Project stores.
    fn has_changes(&self) -> bool {
        self.changed || self.yaml_changed || self.link_changed || self.inputs_changed
    }

    /// Returns the Session to commit, or `None` when the Project already matches.
    ///
    /// A Score that only changes its body or link keeps the current performance
    /// and arrangement revision; only a performance change adopts the rebuilt
    /// Session.
    pub fn candidate(&self, current: &CreativeSession) -> Option<CreativeSession> {
        if !self.has_changes() {
            return None;
        }
        Some(if self.changed {
            self.session.clone()
        } else {
            let mut candidate = current.clone();
            candidate.score_source = self.session.score_source.clone();
            candidate
        })
    }

    /// Keeps the staged resources because canonical state now references them.
    pub fn retain(&mut self) {
        self.staged.clear();
    }

    /// Reports whether a dependency changed while the candidate was prepared.
    pub fn source_changed(&self) -> bool {
        if let Some(source) = self.session.score_source.as_ref()
            && let Some(path) = source.path.as_deref()
            && std::fs::read_to_string(path).map_or(true, |text| text != *source.yaml)
        {
            return true;
        }
        self.dependencies
            .iter()
            .any(|(path, expected)| fingerprint(path).map_or(true, |current| current != *expected))
    }
}

/// Imports a Score YAML file as a new Session.
///
/// # Errors
/// Returns structured diagnostics for Score, source, and instrument failures.
pub fn import(
    params: &ProjectImportScoreParams,
    db: &LibraryDb,
    catalog: &BuiltInInstrumentCatalog,
    scanner: &Path,
    sonalloy: &Path,
) -> Result<ScoreOutcome, ImportError> {
    let data_root = db.data_root();
    let mut document = read(ReadInput {
        path: &params.path,
        bindings: &params.bindings,
        explicit: &params.bindings.keys().cloned().collect(),
        data_root,
        catalog,
        scanner,
        sonalloy,
        previous: None,
        unresolved: UnresolvedPlugins::Reject,
    })?;
    let store = UserInstrumentStore::new(data_root, sonalloy);
    let mut staged = StagedResources::new(db);
    let session = build(&mut document, None, &store, &mut staged, BuildMode::Stage)?;
    Ok(ScoreOutcome {
        session,
        yaml_changed: true,
        changed: true,
        link_changed: true,
        inputs_changed: true,
        diagnostics: warnings(&document.plan, catalog),
        dependencies: std::mem::take(&mut document.dependencies),
        staged,
    })
}

/// Rebuilds a linked Project from its Score file.
///
/// `bindings` replaces or adds to the Project's stored bindings. Bindings the
/// Score no longer uses are dropped.
///
/// # Errors
/// Returns structured diagnostics for Score, source, and instrument failures.
pub fn rebuild(
    previous: &CreativeSession,
    path: Option<&Path>,
    bindings: &BTreeMap<String, PathBuf>,
    db: &LibraryDb,
    catalog: &BuiltInInstrumentCatalog,
    scanner: &Path,
    sonalloy: &Path,
) -> Result<ScoreOutcome, ImportError> {
    rebuild_input(RebuildInput {
        previous,
        path,
        bindings,
        text: None,
        db,
        catalog,
        scanner,
        sonalloy,
        allow_unlinked: false,
    })
}

/// Rebuilds a linked Project from a Score body instead of its linked file.
///
/// The body is resolved against the same folder and bindings as the file, so
/// a rebuild reports whether the file would produce the same sound.
///
/// # Errors
/// Returns structured diagnostics for Score, source, and instrument failures.
pub fn rebuild_from_text(
    previous: &CreativeSession,
    text: &str,
    db: &LibraryDb,
    catalog: &BuiltInInstrumentCatalog,
    scanner: &Path,
    sonalloy: &Path,
) -> Result<ScoreOutcome, ImportError> {
    let bindings = BTreeMap::new();
    rebuild_input(RebuildInput {
        previous,
        path: None,
        bindings: &bindings,
        text: Some(text),
        db,
        catalog,
        scanner,
        sonalloy,
        allow_unlinked: false,
    })
}

/// Links a Project to a Score file that becomes its new source of truth.
///
/// A Project that already links a Score file is refused because that file owns
/// the Score-determined state.
///
/// # Errors
/// Returns structured diagnostics for Score, source, and instrument failures.
pub fn link(
    previous: &CreativeSession,
    path: &Path,
    db: &LibraryDb,
    catalog: &BuiltInInstrumentCatalog,
    scanner: &Path,
    sonalloy: &Path,
) -> Result<ScoreOutcome, ImportError> {
    if previous
        .score_source
        .as_ref()
        .is_some_and(|source| source.path.is_some())
    {
        return Err(ImportError::from(
            "the active Project is already linked to a Score file".to_string(),
        ));
    }
    let bindings = BTreeMap::new();
    rebuild_input(RebuildInput {
        previous,
        path: Some(path),
        bindings: &bindings,
        text: None,
        db,
        catalog,
        scanner,
        sonalloy,
        allow_unlinked: true,
    })
}

fn rebuild_input(input: RebuildInput<'_>) -> Result<ScoreOutcome, ImportError> {
    rebuild_with_probe(
        input,
        &riffra_catalog::plugins::validation::describe_parameters,
    )
}

struct RebuildInput<'a> {
    previous: &'a CreativeSession,
    path: Option<&'a Path>,
    bindings: &'a BTreeMap<String, PathBuf>,
    /// Score body to parse instead of the file at `path`.
    text: Option<&'a str>,
    db: &'a LibraryDb,
    catalog: &'a BuiltInInstrumentCatalog,
    scanner: &'a Path,
    sonalloy: &'a Path,
    allow_unlinked: bool,
}

fn rebuild_with_probe(
    input: RebuildInput<'_>,
    describe: &impl Fn(&Path, &Vst3Plugin, &[DisplayRequest]) -> Result<ParameterDescription, String>,
) -> Result<ScoreOutcome, ImportError> {
    let RebuildInput {
        previous,
        path,
        bindings,
        text,
        db,
        catalog,
        scanner,
        sonalloy,
        allow_unlinked,
    } = input;
    let data_root = db.data_root();
    let source = match previous.score_source.as_ref() {
        Some(source) => Some(source),
        None if allow_unlinked => None,
        None => {
            return Err(ImportError::from(
                "the active Project is not linked to a Score".to_string(),
            ));
        }
    };
    let path = match path {
        Some(path) => path.to_path_buf(),
        None => source
            .and_then(|source| source.path.as_ref())
            .map(PathBuf::from)
            .ok_or_else(|| {
                ImportError::from(
                    "the active Project has no linked Score file; rebuild it with --path"
                        .to_string(),
                )
            })?,
    };
    let mut effective: BTreeMap<String, PathBuf> = source
        .map(|source| {
            source
                .bindings
                .iter()
                .map(|(id, path)| (id.clone(), PathBuf::from(path)))
                .collect()
        })
        .unwrap_or_default();
    effective.extend(bindings.iter().map(|(id, path)| (id.clone(), path.clone())));
    let mut document = read_with_probe(
        ReadInput {
            path: &path,
            bindings: &effective,
            explicit: &bindings.keys().cloned().collect(),
            data_root,
            catalog,
            scanner,
            sonalloy,
            previous: Some(previous),
            unresolved: UnresolvedPlugins::Reject,
        },
        text,
        describe,
        &|definition| inspect_definition(sonalloy, definition),
    )?;
    let store = UserInstrumentStore::new(data_root, sonalloy);
    let mut staged = StagedResources::new(db);
    let session = build(
        &mut document,
        Some(previous),
        &store,
        &mut staged,
        BuildMode::Stage,
    )?;
    let diagnostics = warnings(&document.plan, catalog);
    let dependencies = std::mem::take(&mut document.dependencies);
    let yaml_changed = previous
        .score_source
        .as_ref()
        .is_none_or(|source| *source.yaml != *document.yaml);
    let inputs_changed = previous
        .score_source
        .as_ref()
        .is_none_or(|source| source.production_inputs != document.production_inputs);
    Ok(ScoreOutcome {
        changed: allow_unlinked || previous.score_owned_difference(&session).is_some(),
        link_changed: link_changed(previous, &session),
        inputs_changed,
        session,
        yaml_changed,
        diagnostics,
        dependencies,
        staged,
    })
}

fn link_changed(previous: &CreativeSession, next: &CreativeSession) -> bool {
    match (previous.score_source.as_ref(), next.score_source.as_ref()) {
        (Some(previous), Some(next)) => {
            previous.path != next.path || previous.bindings != next.bindings
        }
        _ => true,
    }
}

/// Validates a Score document without creating a Project or snapshot.
///
/// # Errors
/// Never returns an error; Score problems become diagnostics.
pub fn validate(
    path: &Path,
    bindings: &BTreeMap<String, PathBuf>,
    db: &LibraryDb,
    catalog: &BuiltInInstrumentCatalog,
    scanner: &Path,
    sonalloy: &Path,
) -> ScoreValidation {
    let data_root = db.data_root();
    let mut document = match read(ReadInput {
        path,
        bindings,
        explicit: &bindings.keys().cloned().collect(),
        data_root,
        catalog,
        scanner,
        sonalloy,
        previous: None,
        unresolved: UnresolvedPlugins::Reject,
    }) {
        Ok(document) => document,
        Err(error) => {
            return ScoreValidation {
                valid: false,
                diagnostics: vec![diagnostic(&error)],
                summary: None,
            };
        }
    };
    let store = UserInstrumentStore::new(data_root, sonalloy);
    let mut staged = StagedResources::new(db);
    match build(
        &mut document,
        None,
        &store,
        &mut staged,
        BuildMode::Validate,
    ) {
        Ok(_) => ScoreValidation {
            valid: true,
            diagnostics: warnings(&document.plan, catalog),
            summary: Some(summary(&document.plan)),
        },
        Err(error) => ScoreValidation {
            valid: false,
            diagnostics: vec![diagnostic(&error)],
            summary: None,
        },
    }
}

/// Expands a Score document into its resolved structure without creating a Project.
///
/// # Errors
/// Returns structured diagnostics for Score, source, and instrument failures.
pub fn inspect(
    path: &Path,
    bindings: &BTreeMap<String, PathBuf>,
    events: bool,
    db: &LibraryDb,
    catalog: &BuiltInInstrumentCatalog,
    scanner: &Path,
    sonalloy: &Path,
) -> Result<ScoreInspection, ImportError> {
    let data_root = db.data_root();
    let mut document = read(ReadInput {
        path,
        bindings,
        explicit: &bindings.keys().cloned().collect(),
        data_root,
        catalog,
        scanner,
        sonalloy,
        previous: None,
        unresolved: UnresolvedPlugins::Report,
    })?;
    let store = UserInstrumentStore::new(data_root, sonalloy);
    let mut staged = StagedResources::new(db);
    let session = build(
        &mut document,
        None,
        &store,
        &mut staged,
        BuildMode::Validate,
    )?;
    let plan = &document.plan;
    use score::production::mix::{BusKind, Owner, SendPosition};
    let position = |value| {
        match value {
            SendPosition::Pre => "pre",
            SendPosition::Post => "post",
        }
        .to_owned()
    };
    let mut buses = Vec::new();
    let mut sends = Vec::new();
    let mut sidechains = Vec::new();
    if let Some(mix) = &plan.mix {
        for (id, bus) in &mix.buses {
            buses.push(ScoreBusInspection {
                id: id.clone(),
                kind: match bus.kind {
                    BusKind::Group => "group",
                    BusKind::Return => "return",
                }
                .into(),
                gain_db: bus.gain_db,
                pan: bus.pan,
            });
        }
        for (from, track) in &mix.tracks {
            for (bus, send) in &track.sends {
                sends.push(ScoreSendInspection {
                    from: from.clone(),
                    bus: bus.clone(),
                    level_db: send.level_db,
                    position: position(send.position),
                    enabled: send.enabled,
                });
            }
        }
        for route in &mix.sidechain {
            let (kind, id) = match &route.to.owner {
                Owner::Instrument(id) => ("instrument", Some(id.clone())),
                Owner::Kit(id) => ("kit", Some(id.clone())),
                Owner::Bus(id) => ("bus", Some(id.clone())),
                Owner::Master => ("master", None),
            };
            sidechains.push(ScoreSidechainInspection {
                from: route.from.clone(),
                owner_kind: kind.into(),
                owner_id: id,
                effect: route.to.id.clone(),
                level_db: route.send.level_db,
                position: position(route.send.position),
                enabled: route.send.enabled,
            });
        }
    }
    let audio_clips = plan
        .audio_clips
        .iter()
        .flat_map(|(section, clips)| {
            clips.iter().map(move |clip| ScoreAudioClipInspection {
                id: clip.id.clone(),
                section: section.clone(),
                instrument: clip.instrument.clone(),
                file: clip.file.clone(),
                start_ticks: plan
                    .sections
                    .iter()
                    .filter(|item| item.section == *section)
                    .map(|item| plan.position_tick(item, &clip.at))
                    .collect(),
                offset_seconds: clip.offset_seconds,
                duration_seconds: clip.duration_seconds,
                gain_db: clip.gain_db,
                pan: clip.pan,
                fade_in_seconds: clip.fade_in_seconds,
                fade_out_seconds: clip.fade_out_seconds,
            })
        })
        .collect();
    let declared_effects = score_effects(plan)?;
    let track_inspections = session
        .arrangement
        .tracks
        .iter()
        .filter_map(|track| {
            let (id, kind) = score_track_identity(plan, track)?;
            let (device_id, plugin_name, plugin_identifier) =
                track
                    .instrument
                    .as_ref()
                    .map_or((None, None, None), |instrument| {
                        (
                            Some(instrument.id.clone()),
                            Some(instrument.name.clone()),
                            instrument
                                .as_vst3()
                                .and_then(|plugin| plugin.plugin_identifier.clone()),
                        )
                    });
            let output = track.output_bus_id.as_deref().and_then(|id| {
                session
                    .arrangement
                    .mixer
                    .buses
                    .iter()
                    .find(|bus| bus.id == id)
                    .map(|bus| bus.name.clone())
            });
            Some(ScoreTrackInspection {
                id,
                kind: kind.into(),
                track_id: track.id.clone(),
                name: track.name.clone(),
                gain_db: track.gain_db,
                pan: track.pan,
                output,
                device_id,
                plugin_name,
                plugin_identifier,
                effect_ids: track
                    .effects
                    .iter()
                    .map(|effect| {
                        declared_effects
                            .get(&effect.id)
                            .map_or_else(|| effect.id.to_string(), |declared| declared.id.clone())
                    })
                    .collect(),
                note_count: notes_on_track(&session, &track.id),
            })
        })
        .collect::<Vec<_>>();
    let kit_inspections =
        plan.kits
            .iter()
            .filter_map(|(id, kit)| {
                let score_key = format!("kit:{id}");
                let track =
                    session.arrangement.tracks.iter().find(|track| {
                        track.score_instrument.as_deref() == Some(score_key.as_str())
                    })?;
                let instrument = track.instrument.as_ref()?;
                Some(ScoreKitInspection {
                    id: id.clone(),
                    track_id: track.id.clone(),
                    device_id: instrument.id.clone(),
                    plugin_name: instrument.name.clone(),
                    plugin_identifier: instrument
                        .as_vst3()
                        .and_then(|plugin| plugin.plugin_identifier.clone()),
                    members: plan
                        .kit_members
                        .iter()
                        .filter(|(_, kit_id)| *kit_id == id)
                        .map(|(member, _)| member.clone())
                        .collect(),
                    effect_ids: kit.effects.iter().map(|effect| effect.id.clone()).collect(),
                    note_count: notes_on_track(&session, &track.id),
                })
            })
            .collect::<Vec<_>>();
    let mut effect_inspections = Vec::new();
    let mut push_effects =
        |owner_kind: &str, owner_id: Option<String>, effects: &[EffectDevice]| {
            for effect in effects {
                effect_inspections.push(ScoreEffectInspection {
                    owner_kind: owner_kind.into(),
                    owner_id: owner_id.clone(),
                    id: declared_effects
                        .get(&effect.id)
                        .map_or_else(|| effect.id.to_string(), |declared| declared.id.clone()),
                    plugin_name: effect.name.clone(),
                    plugin_identifier: effect
                        .as_vst3()
                        .and_then(|plugin| plugin.plugin_identifier.clone()),
                    plugin_path: effect
                        .as_vst3()
                        .filter(|plugin| !plugin.disabled_placeholder)
                        .map(|plugin| plugin.path.clone()),
                    native_effect_type: effect.as_internal().map(|native| native.effect_type),
                    bypassed: effect.bypassed,
                });
            }
        };
    for track in &session.arrangement.tracks {
        if let Some((id, kind)) = score_track_identity(plan, track) {
            push_effects(kind, Some(id), &track.effects);
        }
    }
    for bus in &session.arrangement.mixer.buses {
        push_effects("bus", Some(bus.name.clone()), &bus.effects);
    }
    push_effects("master", None, &session.arrangement.mixer.master_effects);
    let automation = session
        .arrangement
        .automation_lanes
        .iter()
        .map(|lane| ScoreAutomationInspection {
            target: automation_target_label(plan, &session, &lane.target),
            interpolation: match lane.interpolation {
                AutomationInterpolation::Linear => "linear",
                AutomationInterpolation::Step => "step",
                AutomationInterpolation::LinearAmplitude { .. } => "linearAmplitude",
            }
            .into(),
            points: lane.points.len(),
        })
        .collect();
    let mut diagnostics = document.unresolved_diagnostics;
    diagnostics.extend(warnings(plan, catalog));
    Ok(ScoreInspection {
        tracks: track_inspections,
        kits: kit_inspections,
        effects: effect_inspections,
        automation,
        summary: summary(plan),
        diagnostics,
        buses,
        sends,
        sidechains,
        audio_clips,
        master_gain_db: plan.mix.as_ref().map(|mix| mix.master_gain_db),
        sections: plan
            .sections
            .iter()
            .map(|section| ScoreSectionInspection {
                name: section.section.clone(),
                bars: section.bars,
                tonic: section.tonic.clone(),
                scale: section.scale.clone(),
                bpm: section.bpm,
                meter: section.meter.clone(),
                start_tick: section.start_tick,
                end_tick: section.end_tick,
                chords: section
                    .chords
                    .iter()
                    .map(|chord| ScoreChordInspection {
                        tick: chord.tick,
                        chord: chord.chord.clone(),
                    })
                    .collect(),
            })
            .collect(),
        instruments: plan
            .instruments
            .keys()
            .map(|id| {
                if let Some(source) = document.sources.get(id) {
                    ScoreInstrumentInspection {
                        id: id.clone(),
                        name: source.name.clone(),
                        kind: ScoreInstrumentKind::Builtin,
                        definition: Some(source.definition.to_string_lossy().into_owned()),
                        built_in: source.built_in.is_some(),
                        plugin_name: None,
                        plugin_identifier: None,
                        plugin_path: None,
                        kit: None,
                    }
                } else {
                    let path = plan.kit_members.get(id).map_or_else(
                        || format!("instruments.{id}.source"),
                        |kit| format!("kits.{kit}.source"),
                    );
                    let plugin = document
                        .production
                        .get(&path)
                        .and_then(ResolvedProduction::plugin);
                    ScoreInstrumentInspection {
                        id: id.clone(),
                        name: plugin.map_or_else(|| id.clone(), |plugin| plugin.name.clone()),
                        kind: if plan.kit_members.contains_key(id) {
                            ScoreInstrumentKind::KitMember
                        } else if plan.audio_instruments.contains(id) {
                            ScoreInstrumentKind::Audio
                        } else {
                            ScoreInstrumentKind::Vst3
                        },
                        definition: None,
                        built_in: false,
                        plugin_name: plugin.map(|plugin| plugin.name.clone()),
                        plugin_identifier: plugin
                            .and_then(|plugin| plugin.plugin.plugin_identifier.clone()),
                        plugin_path: plugin
                            .and_then(|plugin| plugin.entry.as_ref())
                            .map(|entry| entry.path.clone()),
                        kit: plan.kit_members.get(id).cloned(),
                    }
                }
            })
            .collect(),
        lanes: plan
            .lanes
            .iter()
            .map(|lane| ScoreLaneInspection {
                id: lane.id.clone(),
                gain_db: lane.gain_db,
                notes: lane
                    .pattern
                    .events
                    .iter()
                    .filter(|event| matches!(event, MusicalEvent::Note { .. }))
                    .count(),
                controls: lane
                    .pattern
                    .events
                    .iter()
                    .filter(|event| !matches!(event, MusicalEvent::Note { .. }))
                    .count(),
                events: if events {
                    lane.pattern
                        .events
                        .iter()
                        .enumerate()
                        .map(|(index, event)| {
                            let origin = &lane.sources[index];
                            json!({
                                "event": event,
                                "path": origin.path,
                                "line": origin.line,
                                "column": origin.column,
                                "section": origin.section,
                                "occurrence": origin.occurrence,
                                "bar": origin.bar,
                                "step": origin.step,
                            })
                        })
                        .collect()
                } else {
                    Vec::new()
                },
            })
            .collect(),
        performance_controls: if events {
            plan.performance_controls
                .iter()
                .map(|control| {
                    json!({
                        "source": control.source,
                        "tick": control.tick,
                        "atQuarters": control.at_quarters,
                        "event": match control.kind {
                            score::PerformanceControlKind::KeySwitch { note, mode, down } => json!({
                                "type": "keySwitch",
                                "note": note,
                                "mode": match mode {
                                    KeySwitchMode::Hold => "hold",
                                    KeySwitchMode::Latch => "latch",
                                },
                                "down": down,
                            }),
                            score::PerformanceControlKind::ControlChange { number, value } => {
                                json!({"type": "controlChange", "number": number, "value": value})
                            }
                        },
                        "path": control.path,
                        "line": control.line,
                        "column": control.column,
                        "section": control.section,
                        "occurrence": control.occurrence,
                        "bar": control.bar,
                        "step": control.step,
                    })
                })
                .collect()
        } else {
            Vec::new()
        },
    })
}

fn score_track_identity(plan: &ScorePlan, track: &Track) -> Option<(String, &'static str)> {
    let score = track.score_instrument.as_deref()?;
    if let Some(kit) = score
        .strip_prefix("kit:")
        .filter(|kit| plan.kits.contains_key(*kit))
    {
        Some((kit.to_owned(), "kit"))
    } else if plan.audio_instruments.contains(score) {
        Some((score.to_owned(), "audio"))
    } else {
        Some((score.to_owned(), "instrument"))
    }
}

/// Returns every declared effect by the device it becomes in the Project.
pub(crate) fn score_effects(
    plan: &ScorePlan,
) -> Result<BTreeMap<DeviceId, &score::production::EffectSpec>, ImportError> {
    let instruments = plan
        .production_effects
        .iter()
        .map(|(id, effects)| (owner_instrument(id), effects));
    let kits = plan
        .kits
        .iter()
        .map(|(id, kit)| (owner_kit(id), &kit.effects));
    let mix = plan.mix.iter().flat_map(|mix| {
        mix.buses
            .iter()
            .map(|(id, bus)| (owner_bus(id), &bus.effects))
            .chain([("master".to_owned(), &mix.master_effects)])
    });
    instruments
        .chain(kits)
        .chain(mix)
        .flat_map(|(owner, effects)| {
            effects
                .iter()
                .map(move |effect| Ok((effect_device_id(&owner, &effect.id)?, effect)))
        })
        .collect()
}

fn notes_on_track(session: &CreativeSession, track_id: &TrackId) -> usize {
    session
        .arrangement
        .midi_clips
        .iter()
        .filter(|clip| clip.track_id == *track_id)
        .map(|clip| clip.notes.len())
        .sum()
}

fn automation_target_label(
    plan: &ScorePlan,
    session: &CreativeSession,
    target: &AutomationTarget,
) -> String {
    let track_label = |track_id: &TrackId| {
        session
            .arrangement
            .tracks
            .iter()
            .find(|track| track.id == *track_id)
            .and_then(|track| score_track_identity(plan, track))
            .map_or_else(
                || format!("track:{track_id}"),
                |(id, kind)| format!("{kind}:{id}"),
            )
    };
    match target {
        AutomationTarget::TrackMix {
            track_id,
            parameter,
        } => format!(
            "{}:{}",
            track_label(track_id),
            match parameter {
                TrackMixParameter::Volume => "volume",
                TrackMixParameter::Pan => "pan",
            }
        ),
        AutomationTarget::BusMix { bus_id, parameter } => format!(
            "bus:{}:{}",
            session
                .arrangement
                .mixer
                .buses
                .iter()
                .find(|bus| bus.id == *bus_id)
                .map_or_else(|| bus_id.clone(), |bus| bus.name.clone()),
            match parameter {
                BusMixParameter::Gain => "gain",
                BusMixParameter::Pan => "pan",
            }
        ),
        AutomationTarget::MasterGain => "master:gain".to_owned(),
        AutomationTarget::SendLevel { send_id } => {
            let send = session
                .arrangement
                .mixer
                .sends
                .iter()
                .find(|send| send.id == *send_id);
            send.map_or_else(
                || format!("send:{send_id}"),
                |send| {
                    let bus = session
                        .arrangement
                        .mixer
                        .buses
                        .iter()
                        .find(|bus| bus.id == send.return_bus_id)
                        .map_or_else(|| send.return_bus_id.clone(), |bus| bus.name.clone());
                    format!("{}:send:{bus}", track_label(&send.track_id))
                },
            )
        }
        AutomationTarget::SidechainSendLevel { sidechain_send_id } => {
            let send = session
                .arrangement
                .mixer
                .sidechain_sends
                .iter()
                .find(|send| send.id == *sidechain_send_id);
            send.map_or_else(
                || format!("sidechain:{sidechain_send_id}"),
                |send| {
                    format!(
                        "{}:sidechain:{}",
                        track_label(&send.source_track_id),
                        send.target_device_id
                    )
                },
            )
        }
        AutomationTarget::DeviceParameter {
            device_id,
            parameter_id,
        } => format!("device:{device_id}:{parameter_id}"),
    }
}

fn score_error(error: score::Error) -> ImportError {
    ImportError {
        message: error.to_string(),
        details: *error.detail,
    }
}

fn diagnostic(error: &ImportError) -> ScoreDiagnostic {
    ScoreDiagnostic {
        severity: ScoreDiagnosticSeverity::Error,
        path: error.details["path"]
            .as_str()
            .unwrap_or_default()
            .to_owned(),
        message: error.message.clone(),
        line: error.details["line"].as_u64().unwrap_or(0) as usize,
        column: error.details["column"].as_u64().unwrap_or(0) as usize,
        detail: Some(error.details.clone()),
    }
}

fn warning(plan: &ScorePlan, path: String, message: String) -> ScoreDiagnostic {
    let detail = plan.source_detail(&path, &message);
    ScoreDiagnostic {
        severity: ScoreDiagnosticSeverity::Warning,
        path,
        line: detail["line"].as_u64().unwrap_or(0) as usize,
        column: detail["column"].as_u64().unwrap_or(0) as usize,
        message,
        detail: Some(detail),
    }
}

fn warnings(plan: &ScorePlan, catalog: &BuiltInInstrumentCatalog) -> Vec<ScoreDiagnostic> {
    let mut diagnostics = plan
        .warnings
        .iter()
        .map(|issue| warning(plan, issue.path.clone(), issue.message.clone()))
        .collect::<Vec<_>>();
    for (id, spec) in &plan.instruments {
        if !is_production_instrument(plan, id) && !has_builtin_source(spec) {
            let path = format!("instruments.{id}");
            let message = format!("instrument `{id}` has no sound source");
            diagnostics.push(warning(plan, path, message));
        }
        if spec.get("trigger_note_midi").is_none()
            && let Some(origin) = plan
                .lanes
                .iter()
                .filter(|lane| lane.id == *id)
                .flat_map(|lane| &lane.sources)
                .find(|origin| origin.trigger)
        {
            let path = format!("instruments.{id}.trigger_note_midi");
            let message = format!(
                "instrument `{id}` has no `{path}`; using MIDI note 60 for trigger at score quarter {}",
                origin.at_quarters
            );
            diagnostics.push(warning(plan, path, message));
        }
    }
    diagnostics.extend(recommended_range_warnings(plan, catalog));
    diagnostics
}

fn recommended_range_warnings(
    plan: &ScorePlan,
    catalog: &BuiltInInstrumentCatalog,
) -> Vec<ScoreDiagnostic> {
    plan.instruments
        .iter()
        .filter(|(id, _)| {
            !plan.kit_members.contains_key(*id)
                && !plan.audio_instruments.contains(*id)
                && !plan.production_sources.contains_key(*id)
        })
        .filter_map(|(id, spec)| {
            let preset = spec.get("preset").and_then(Value::as_str)?;
            let definition = catalog.resolve(&preset_id(preset)).ok()?;
            let range = &definition.summary.recommended_range;
            let notes = plan
                .lanes
                .iter()
                .filter(|lane| lane.id == *id)
                .flat_map(|lane| &lane.pattern.events)
                .filter_map(|event| match event {
                    MusicalEvent::Note { note, .. } => Some(*note),
                    _ => None,
                })
                .filter(|note| *note < range.min_midi || *note > range.max_midi)
                .collect::<Vec<_>>();
            if notes.is_empty() {
                return None;
            }
            let lowest = notes.iter().copied().min().expect("notes are not empty");
            let highest = notes.iter().copied().max().expect("notes are not empty");
            let path = format!("instruments.{id}.preset");
            let message = format!(
                "{} notes outside the recommended MIDI range {}..={} (lowest {lowest}, highest {highest})",
                notes.len(),
                range.min_midi,
                range.max_midi
            );
            Some(warning(plan, path, message))
        })
        .collect()
}

fn summary(plan: &ScorePlan) -> ScoreSummary {
    ScoreSummary {
        title: plan.title.clone(),
        ticks_per_beat: plan.ticks_per_beat,
        length_ticks: plan.length_ticks,
        section_count: plan.sections.len(),
        instrument_count: plan.instruments.len(),
        lane_count: plan.lanes.len(),
        note_count: plan
            .lanes
            .iter()
            .flat_map(|lane| &lane.pattern.events)
            .filter(|event| matches!(event, MusicalEvent::Note { .. }))
            .count(),
        control_count: plan
            .lanes
            .iter()
            .flat_map(|lane| &lane.pattern.events)
            .filter(|event| !matches!(event, MusicalEvent::Note { .. }))
            .count()
            + plan.performance_controls.len(),
    }
}

struct ReadInput<'a> {
    path: &'a Path,
    bindings: &'a BTreeMap<String, PathBuf>,
    explicit: &'a BTreeSet<String>,
    data_root: &'a Path,
    catalog: &'a BuiltInInstrumentCatalog,
    scanner: &'a Path,
    sonalloy: &'a Path,
    previous: Option<&'a CreativeSession>,
    unresolved: UnresolvedPlugins,
}

fn read(input: ReadInput<'_>) -> Result<ScoreDocument, ImportError> {
    let sonalloy = input.sonalloy.to_path_buf();
    read_with_probe(
        input,
        None,
        &riffra_catalog::plugins::validation::describe_parameters,
        &|definition| inspect_definition(&sonalloy, definition),
    )
}

fn read_with_probe(
    input: ReadInput<'_>,
    text: Option<&str>,
    describe: &impl Fn(&Path, &Vst3Plugin, &[DisplayRequest]) -> Result<ParameterDescription, String>,
    inspect: &impl Fn(&Path) -> Result<Value, String>,
) -> Result<ScoreDocument, ImportError> {
    let ReadInput {
        path,
        bindings,
        explicit,
        data_root,
        catalog,
        scanner,
        sonalloy: _,
        previous,
        unresolved,
    } = input;
    let yaml = match text {
        Some(text) => text.to_owned(),
        None => std::fs::read_to_string(path)
            .map_err(|error| format!("could not read score: {}: {error}", path.display()))?,
    };
    let path = std::fs::canonicalize(path).map_err(|error| error.to_string())?;
    let plan = score::compile(&yaml).map_err(score_error)?;
    let base = path.parent().expect("canonical file has a parent");
    let mut dependencies = Dependencies::new();
    record_dependency(&mut dependencies, &path).map_err(ImportError::from)?;
    validate_audio(&plan, base, &mut dependencies)?;
    let resolution = resolve_production(
        ProductionResolutionInput {
            plan: &plan,
            base,
            data_root,
            scanner,
            dependencies: &mut dependencies,
            previous,
            unresolved,
        },
        describe,
    )?;
    let missing: Vec<_> = plan
        .instruments
        .iter()
        .filter(|(id, spec)| {
            spec["external"] == true
                && !bindings.contains_key(*id)
                && !is_production_instrument(&plan, id)
        })
        .map(|(id, _)| id.clone())
        .collect();
    if !missing.is_empty() {
        return Err(ImportError {
            message: format!(
                "external instrument definitions required: {}",
                missing.join(", ")
            ),
            details: json!({"kind":"scoreBindingsRequired", "instrumentIds":missing}),
        });
    }
    for id in bindings.keys() {
        if explicit.contains(id)
            && plan
                .instruments
                .get(id)
                .is_none_or(|spec| spec["external"] != true)
        {
            return Err(format!("binding '{id}' does not identify an external instrument").into());
        }
    }
    let mut resolved = BTreeMap::<PathBuf, Source>::new();
    let mut sources = BTreeMap::new();
    let mut effective = BTreeMap::new();
    for (id, spec) in &plan.instruments {
        if is_production_instrument(&plan, id) || !has_builtin_source(spec) {
            continue;
        }
        let field = format!("instruments.{id}");
        let definition =
            resolve_definition(spec, bindings.get(id), base, catalog).map_err(|message| {
                ImportError {
                    details: plan.source_detail(&field, &message),
                    message,
                }
            })?;
        let canonical =
            std::fs::canonicalize(&definition).map_err(|error| format!("{field}: {error}"))?;
        record_dependency(&mut dependencies, &canonical).map_err(|message| ImportError {
            details: plan.source_detail(&field, &message),
            message,
        })?;
        if spec["external"] == true {
            effective.insert(id.clone(), canonical.clone());
        }
        if !resolved.contains_key(&canonical) {
            let report = inspect(&canonical)?;
            let built_in = spec["preset"].as_str().and_then(|preset| {
                let preset_id = preset_id(preset);
                let builtin = catalog.resolve(&preset_id).ok()?;
                let source = std::fs::read_to_string(&canonical).ok()?;
                (source == builtin.definition_json
                    && package_matches(canonical.parent()?, &builtin.base_dir))
                .then_some(BuiltIn {
                    preset_id,
                    definition_json: builtin.definition_json.clone(),
                })
            });
            let name = report["name"].as_str().unwrap_or(id).to_owned();
            resolved.insert(
                canonical.clone(),
                Source {
                    definition: canonical.clone(),
                    name,
                    report,
                    built_in,
                },
            );
        }
        sources.insert(id.clone(), resolved[&canonical].clone());
    }
    Ok(ScoreDocument {
        path,
        yaml,
        plan,
        bindings: effective,
        sources,
        production: resolution.production,
        automation: resolution.automation,
        production_inputs: resolution.inputs,
        unresolved_automation: resolution.unresolved_automation,
        unresolved_diagnostics: resolution.unresolved_diagnostics,
        dependencies,
    })
}

/// How a Score build treats resources that outlive the candidate Session.
#[derive(Clone, Copy, PartialEq, Eq)]
enum BuildMode {
    /// Stage snapshots and assets for a candidate that may be accepted.
    Stage,
    /// Resolve the same structure without writing persistent resources.
    Validate,
}

/// Snapshots staged for a candidate and discarded unless it is accepted.
struct StagedResources {
    library: LibraryDb,
    snapshots: BTreeSet<PathBuf>,
    assets: Vec<(AssetId, String)>,
}

impl StagedResources {
    fn new(db: &LibraryDb) -> Self {
        Self {
            library: db.clone(),
            snapshots: BTreeSet::new(),
            assets: Vec::new(),
        }
    }

    fn clear(&mut self) {
        self.snapshots.clear();
        self.assets.clear();
    }
}

impl Drop for StagedResources {
    fn drop(&mut self) {
        for snapshot in &self.snapshots {
            if let Err(error) = std::fs::remove_dir_all(snapshot) {
                tracing::warn!(%error, "score instrument snapshot cleanup failed");
            }
        }
        for (id, location) in &self.assets {
            if let Err(error) =
                riffra_host::discard_staged_audio_import(&self.library, id, location)
            {
                tracing::warn!(%error, %id, "score audio asset cleanup failed");
            }
        }
    }
}

/// Builds the canonical Session for one resolved Score document.
fn build(
    document: &mut ScoreDocument,
    previous: Option<&CreativeSession>,
    store: &UserInstrumentStore,
    staged: &mut StagedResources,
    mode: BuildMode,
) -> Result<CreativeSession, ImportError> {
    validate_performance(&document.plan, &document.sources, mode)?;
    let ScoreDocument {
        path,
        yaml,
        plan,
        bindings,
        sources,
        production,
        automation: resolved_automation,
        production_inputs: _,
        unresolved_automation,
        unresolved_diagnostics: _,
        dependencies,
    } = document;
    let sources = sources.clone();
    for (id, spec) in &plan.instruments {
        if plan.audio_instruments.contains(id) || plan.kit_members.contains_key(id) {
            continue;
        }
        if plan.lanes.iter().any(|lane| lane.id == *id) {
            continue;
        }
        let mut pattern = plan.timeline.clone();
        pattern.events.clear();
        plan.lanes.push(ScoreLane {
            id: id.clone(),
            gain_db: spec["gain_db"].as_f64().unwrap_or(0.0),
            pattern,
            sources: Vec::new(),
        });
    }
    plan.lanes.sort_by(|first, second| {
        first
            .id
            .cmp(&second.id)
            .then(first.gain_db.total_cmp(&second.gain_db))
    });
    let previous_tracks: Vec<&Track> = previous
        .map(|session| {
            session
                .arrangement
                .tracks
                .iter()
                .filter(|track| track.score_instrument.is_some())
                .collect()
        })
        .unwrap_or_default();
    let claims = match_tracks(plan, &previous_tracks);
    let mut score_ids = ScoreIds::kept(&claims);
    let mut claimed_tracks = claims
        .values()
        .map(|track| track.id.clone())
        .collect::<BTreeSet<_>>();
    let mut assignment = BTreeMap::<PathBuf, TrackInstrument>::new();
    let mut tracks = Vec::with_capacity(
        plan.lanes.len() + plan.kits.len() + plan.audio_instruments.len() + previous_tracks.len(),
    );
    let mut clips = Vec::with_capacity(plan.lanes.len() + plan.kits.len());
    let mut instrument_tracks = BTreeMap::<String, Vec<TrackId>>::new();
    let mut kit_tracks = BTreeMap::<String, TrackId>::new();
    for (index, lane) in plan.lanes.iter().enumerate() {
        if plan.kit_members.contains_key(&lane.id)
            || plan.audio_instruments.contains(&lane.id)
            || plan.kits.contains_key(&lane.id)
        {
            continue;
        }
        let spec = &plan.instruments[&lane.id];
        let claimed = claims.get(&index).copied();
        // A new lane reserves both ids first so its track and device share a number.
        let lane_ids = claimed
            .is_none()
            .then(|| score_ids.lane(&lane.id))
            .transpose()?;
        let resolved = production.get(&format!("instruments.{}.source", lane.id));
        let velocity = resolved.and_then(ResolvedProduction::velocity);
        let (mut instrument, reused) =
            if let Some(ResolvedProduction::Source { plugin, .. }) = resolved {
                let (instrument, reused) = vst3_instrument(plugin, claimed)?;
                (Some(instrument), reused)
            } else if let Some(source) = sources.get(&lane.id) {
                match claimed.and_then(|track| track.instrument.as_ref()) {
                    Some(existing) if compatible(existing, source, store)? => {
                        (Some(existing.clone()), true)
                    }
                    _ => (
                        Some(assigned(source, store, staged, mode, &mut assignment)?),
                        false,
                    ),
                }
            } else {
                (None, false)
            };
        if !reused && let Some(instrument) = instrument.as_mut() {
            instrument.id = match &lane_ids {
                Some(lane_ids) => lane_ids.source.clone(),
                None => score_ids.replace_source(
                    claimed.and_then(|track| track.instrument.as_ref()),
                    &lane.id,
                )?,
            };
        }
        let mut track = match claimed {
            Some(previous) => previous.clone(),
            None => Track::instrument(
                lane_ids.expect("a new lane reserves its ids").track,
                lane.id.clone(),
            ),
        };
        track.instrument = instrument;
        track.kind = TrackKind::Instrument;
        track.gain_db = lane.gain_db;
        track.pan = spec["pan"].as_f64().unwrap_or(0.0);
        track.pan_law = PanLaw::LinearBalance;
        track.effects.clear();
        track.score_instrument = Some(lane.id.clone());
        track.external_audio_source_track_ids.clear();
        let previous_clip = claimed.and_then(|claimed| {
            previous.and_then(|session| {
                session
                    .arrangement
                    .midi_clips
                    .iter()
                    .find(|clip| clip.track_id == claimed.id)
            })
        });
        let events = lane.pattern.events.clone();
        let clip = midi_clip(
            previous_clip,
            &lane.id,
            &track.id,
            plan.length_ticks,
            &events,
            plan.performance_controls
                .iter()
                .filter(|control| control.source == lane.id),
            velocity,
        )?;
        instrument_tracks
            .entry(lane.id.clone())
            .or_default()
            .push(track.id.clone());
        tracks.push(track);
        clips.push(clip);
    }
    for kit_id in plan.kits.keys() {
        let score_key = format!("kit:{kit_id}");
        let claimed = claim_track(&previous_tracks, &mut claimed_tracks, |track| {
            track.kind == TrackKind::Instrument
                && track.score_instrument.as_deref() == Some(score_key.as_str())
        });
        let key = format!("kits.{kit_id}.source");
        let Some(ResolvedProduction::Source { plugin, velocity }) = production.get(&key) else {
            let message = format!("kit {kit_id} has no resolved VST3 source");
            return Err(ImportError {
                details: plan.source_detail(&key, &message),
                message,
            });
        };
        let (mut instrument, reused) = vst3_instrument(plugin, claimed)?;
        instrument.name = plugin.name.clone();
        if !reused {
            instrument.id = score_source_id(kit_id, 1)?;
        }
        let mut track = match claimed {
            Some(previous) => previous.clone(),
            None => Track::instrument(score_track_id(kit_id, 1)?, kit_id.clone()),
        };
        if claimed.is_none() {
            track.name = kit_id.clone();
        }
        track.instrument = Some(instrument);
        track.kind = TrackKind::Instrument;
        let track_mix = plan.mix.as_ref().and_then(|mix| mix.tracks.get(kit_id));
        track.gain_db = track_mix.and_then(|track| track.gain_db).unwrap_or(0.0);
        track.pan = track_mix.and_then(|track| track.pan).unwrap_or(0.0);
        track.pan_law = PanLaw::LinearBalance;
        track.effects.clear();
        track.external_audio_source_track_ids.clear();
        track.score_instrument = Some(score_key.clone());
        let mut events = Vec::new();
        for lane in plan
            .lanes
            .iter()
            .filter(|lane| plan.kit_members.get(&lane.id) == Some(kit_id) || lane.id == *kit_id)
        {
            // Kit members contribute only their trigger notes; controls that
            // target the kit id itself (unified sustain/pitch-bend/mod-wheel/
            // aftertouch) ride the kit lane and belong on the kit clip.
            let member_lane = plan.kit_members.get(&lane.id) == Some(kit_id);
            events.extend(
                lane.pattern
                    .events
                    .iter()
                    .filter(|event| {
                        if member_lane {
                            matches!(event, MusicalEvent::Note { .. })
                        } else {
                            !matches!(event, MusicalEvent::Note { .. })
                        }
                    })
                    .cloned(),
            );
        }
        events.sort_by_key(|event| match event {
            MusicalEvent::Note { tick, .. }
            | MusicalEvent::SustainPedal { tick, .. }
            | MusicalEvent::PitchBend { tick, .. }
            | MusicalEvent::ModWheel { tick, .. }
            | MusicalEvent::Aftertouch { tick, .. }
            | MusicalEvent::ParameterChange { tick, .. }
            | MusicalEvent::ParameterRamp { tick, .. } => *tick,
        });
        let previous_clip = claimed.and_then(|claimed| {
            previous.and_then(|session| {
                session
                    .arrangement
                    .midi_clips
                    .iter()
                    .find(|clip| clip.track_id == claimed.id)
            })
        });
        let clip = midi_clip(
            previous_clip,
            kit_id,
            &track.id,
            plan.length_ticks,
            &events,
            plan.performance_controls
                .iter()
                .filter(|control| control.source == *kit_id),
            velocity.as_deref(),
        )?;
        kit_tracks.insert(kit_id.clone(), track.id.clone());
        tracks.push(track);
        clips.push(clip);
    }
    for id in &plan.audio_instruments {
        let spec = &plan.instruments[id];
        let claimed = claim_track(&previous_tracks, &mut claimed_tracks, |track| {
            track.kind == TrackKind::Audio && track.score_instrument.as_deref() == Some(id.as_str())
        });
        let mut track = match claimed {
            Some(track) => track.clone(),
            None => Track::audio(score_track_id(id, 1)?, id.clone()),
        };
        if claimed.is_none() {
            track.name = id.clone();
        }
        track.kind = TrackKind::Audio;
        track.instrument = None;
        track.gain_db = spec["gain_db"].as_f64().unwrap_or(0.0);
        track.pan = spec["pan"].as_f64().unwrap_or(0.0);
        track.pan_law = PanLaw::LinearBalance;
        track.effects.clear();
        track.external_audio_source_track_ids.clear();
        track.score_instrument = Some(id.clone());
        instrument_tracks
            .entry(id.clone())
            .or_default()
            .push(track.id.clone());
        tracks.push(track);
    }
    for track in &mut tracks {
        let Some(id) = track.score_instrument.as_deref() else {
            continue;
        };
        let Some(input) = plan
            .instruments
            .get(id)
            .and_then(|spec| spec["audio_input"].as_str())
        else {
            continue;
        };
        track.external_audio_source_track_ids = instrument_tracks
            .get(input)
            .ok_or_else(|| {
                let path = format!("instruments.{id}.audio_input");
                let message = format!("unknown audio input part '{input}'");
                ImportError {
                    details: plan.source_detail(&path, &message),
                    message,
                }
            })?
            .clone();
    }
    attach_track_effects(
        plan,
        production,
        &mut tracks,
        &instrument_tracks,
        &kit_tracks,
    )?;
    let mixer = build_mixer(
        plan,
        production,
        previous,
        &mut tracks,
        &instrument_tracks,
        &kit_tracks,
    )?;
    let structure = AutomationStructure {
        plan,
        resolved: resolved_automation,
        unresolved: unresolved_automation,
        instrument_tracks: &instrument_tracks,
        kit_tracks: &kit_tracks,
        tracks: &tracks,
        mixer: &mixer,
    };
    let mut automation = build_automation(&structure, previous)?;
    let base = path.parent().expect("canonical file has a parent");
    let mut audio_clips = build_audio_clips(
        plan,
        base,
        previous,
        staged,
        mode,
        &instrument_tracks,
        dependencies,
    )?;

    let regions = plan
        .sections
        .iter()
        .enumerate()
        .map(|(index, section)| TimelineRegion {
            id: previous
                .and_then(|session| session.arrangement.regions.get(index))
                .filter(|region| {
                    region.name == section.section && region.start_tick.0 == section.start_tick
                })
                .map_or_else(
                    || format!("score:region:{}", riffra_core::new_instance_id()),
                    |region| region.id.clone(),
                ),
            name: section.section.clone(),
            start_tick: TimelineTick(section.start_tick),
            end_tick: TimelineTick(section.end_tick),
        })
        .collect::<Vec<_>>();
    let harmony = harmony_events(plan)?;

    let mut session = previous
        .cloned()
        .unwrap_or_else(|| CreativeSession::new(riffra_core::now_ms()));
    if session.arrangement.timebase.ppq != u32::from(plan.ticks_per_beat) {
        let timebase = ProjectTimebase {
            ppq: u32::from(plan.ticks_per_beat),
            tempo_changes: session.arrangement.timebase.tempo_changes.clone(),
            time_signature_changes: session.arrangement.timebase.time_signature_changes.clone(),
        };
        session
            .arrangement
            .update_timebase(timebase)
            .map_err(|error| error.to_string())?;
    }
    if previous.is_some() {
        session.arrangement.revision = session.arrangement.revision.saturating_add(1);
    }
    session.project_name = Some(plan.title.clone());
    session.score_source = Some(ScoreSource {
        file_name: path
            .file_name()
            .map_or_else(String::new, |name| name.to_string_lossy().into_owned()),
        yaml: yaml.as_str().into(),
        path: Some(path.to_string_lossy().into_owned()),
        bindings: bindings
            .iter()
            .map(|(id, path)| (id.clone(), path.to_string_lossy().into_owned()))
            .collect(),
        production_inputs: document.production_inputs.clone(),
    });
    session.arrangement.timebase = ProjectTimebase {
        ppq: u32::from(plan.ticks_per_beat),
        tempo_changes: plan
            .timeline
            .tempo_changes
            .iter()
            .map(|change| TempoChange {
                tick: change.tick,
                bpm: change.bpm,
            })
            .collect(),
        time_signature_changes: plan
            .timeline
            .time_signature_changes
            .iter()
            .map(|change| TimeSignatureChange {
                tick: change.tick,
                numerator: change.numerator,
                denominator: change.denominator,
            })
            .collect(),
    };
    session.settings.master_db = plan.mix.as_ref().map_or(0.0, |mix| mix.master_gain_db);
    session.settings.mixdown.musical_end_tick = plan.length_ticks;
    session.settings.mixdown.fade_out_seconds = plan.fade_out_seconds;
    session.settings.mixdown.mastering = plan.master.as_ref().map(|master| LoudnessMastering {
        integrated_lufs: master["target_lufs"].as_f64().expect("validated loudness"),
        true_peak_db: master["max_true_peak_db"]
            .as_f64()
            .expect("validated true peak"),
        loudness_range_lu: master["target_lra_lu"].as_f64(),
    });
    let previous_track_ids = previous_tracks
        .iter()
        .map(|track| track.id.clone())
        .collect::<BTreeSet<_>>();
    let mut retained_tracks = Vec::new();
    if let Some(previous) = previous {
        for track in &previous.arrangement.tracks {
            if track.score_instrument.is_none() {
                retained_tracks.push(track.clone());
            }
        }
    }
    let retained_track_ids = retained_tracks
        .iter()
        .map(|track| track.id.clone())
        .collect::<BTreeSet<_>>();
    let (retained_clips, retained_audio_clips) = previous.map_or_else(
        || (Vec::new(), Vec::new()),
        |previous| {
            (
                previous
                    .arrangement
                    .midi_clips
                    .iter()
                    .filter(|clip| retained_track_ids.contains(&clip.track_id))
                    .cloned()
                    .collect::<Vec<_>>(),
                previous
                    .arrangement
                    .audio_clips
                    .iter()
                    .filter(|clip| retained_track_ids.contains(&clip.track_id))
                    .cloned()
                    .collect::<Vec<_>>(),
            )
        },
    );
    tracks.extend(retained_tracks);
    {
        let track_ids = tracks
            .iter()
            .map(|track| track.id.clone())
            .collect::<BTreeSet<_>>();
        let group_ids = mixer
            .buses
            .iter()
            .filter(|bus| bus.kind == MixBusKind::Group)
            .map(|bus| bus.id.clone())
            .collect::<BTreeSet<_>>();
        for track in tracks
            .iter_mut()
            .filter(|track| track.score_instrument.is_none())
        {
            if track
                .output_bus_id
                .as_ref()
                .is_some_and(|id| !group_ids.contains(id))
            {
                track.output_bus_id = None;
            }
            track
                .external_audio_source_track_ids
                .retain(|id| track_ids.contains(id) && *id != track.id);
        }
    }
    clips.extend(retained_clips);
    if let Some(previous) = previous {
        let track_ids = tracks
            .iter()
            .map(|track| track.id.clone())
            .collect::<BTreeSet<_>>();
        let bus_ids = mixer
            .buses
            .iter()
            .map(|bus| bus.id.clone())
            .collect::<BTreeSet<_>>();
        let send_ids = mixer
            .sends
            .iter()
            .map(|send| send.id.clone())
            .collect::<BTreeSet<_>>();
        let sidechain_ids = mixer
            .sidechain_sends
            .iter()
            .map(|send| send.id.clone())
            .collect::<BTreeSet<_>>();
        let mut device_ids = tracks
            .iter()
            .flat_map(|track| track.effects.iter().map(|effect| effect.id.clone()))
            .collect::<BTreeSet<_>>();
        device_ids.extend(
            tracks
                .iter()
                .filter_map(|track| track.instrument.as_ref())
                .map(|instrument| instrument.id.clone()),
        );
        device_ids.extend(
            mixer
                .buses
                .iter()
                .flat_map(|bus| bus.effects.iter().map(|effect| effect.id.clone())),
        );
        device_ids.extend(mixer.master_effects.iter().map(|effect| effect.id.clone()));
        automation.extend(
            previous
                .arrangement
                .automation_lanes
                .iter()
                .filter(|lane| {
                    let score_owned = targets_track(&lane.target, &previous_track_ids);
                    !score_owned
                        && match &lane.target {
                            AutomationTarget::TrackMix { track_id, .. } => {
                                track_ids.contains(track_id)
                            }
                            AutomationTarget::BusMix { bus_id, .. } => {
                                !bus_id.starts_with("score:bus:") && bus_ids.contains(bus_id)
                            }
                            AutomationTarget::MasterGain => false,
                            AutomationTarget::SendLevel { send_id } => {
                                !send_id.as_str().starts_with("score:send:")
                                    && send_ids.contains(send_id)
                            }
                            AutomationTarget::SidechainSendLevel { sidechain_send_id } => {
                                !sidechain_send_id.as_str().starts_with("score:sidechain:")
                                    && sidechain_ids.contains(sidechain_send_id)
                            }
                            AutomationTarget::DeviceParameter { device_id, .. } => {
                                !device_id.as_str().starts_with("score:")
                                    && device_ids.contains(device_id)
                            }
                        }
                })
                .cloned(),
        );
    }
    session.arrangement.tracks = tracks;
    session.arrangement.midi_clips = clips;
    audio_clips.extend(retained_audio_clips);
    session.arrangement.audio_clips = audio_clips;
    session.arrangement.automation_lanes = automation;
    session.arrangement.regions = regions;
    session.arrangement.harmony_events = harmony;
    session.arrangement.mixer = mixer;
    session.validate_and_normalize().map_err(ImportError::from)
}

/// Builds audio clips for every Score audio declaration and every section occurrence.
fn build_audio_clips(
    plan: &ScorePlan,
    base: &Path,
    previous: Option<&CreativeSession>,
    staged: &mut StagedResources,
    mode: BuildMode,
    instrument_tracks: &BTreeMap<String, Vec<TrackId>>,
    dependencies: &Dependencies,
) -> Result<Vec<AudioClip>, ImportError> {
    use num_traits::ToPrimitive;
    let mut clips = Vec::new();
    let mut imported = BTreeMap::<PathBuf, AssetId>::new();
    let mut imported_digest = BTreeMap::<Fingerprint, AssetId>::new();
    let previous_assets = previous
        .map(|session| {
            session
                .arrangement
                .audio_clips
                .iter()
                .map(|clip| clip.asset_id.clone())
                .collect::<BTreeSet<_>>()
        })
        .unwrap_or_default();
    let mut previous_digests = BTreeMap::<AssetId, Option<Fingerprint>>::new();
    let mut asset_for_file = |file: &Path, name: &str| -> Result<AssetId, ImportError> {
        if let Some(asset_id) = imported.get(file) {
            return Ok(asset_id.clone());
        }
        let digest = if mode == BuildMode::Stage {
            Some(
                dependencies
                    .get(file)
                    .cloned()
                    .ok_or_else(|| format!("audio clip {} was not validated", file.display()))?,
            )
        } else {
            None
        };
        if let Some(digest) = &digest
            && let Some(asset_id) = imported_digest.get(digest)
        {
            imported.insert(file.to_path_buf(), asset_id.clone());
            return Ok(asset_id.clone());
        }
        if let Some(digest) = &digest {
            for asset_id in &previous_assets {
                let previous_digest =
                    previous_digests.entry(asset_id.clone()).or_insert_with(|| {
                        riffra_host::load(&staged.library, asset_id)
                            .ok()
                            .flatten()
                            .filter(|asset| asset.kind == AssetKind::Audio)
                            .and_then(|asset| fingerprint(Path::new(&asset.content_location)).ok())
                    });
                if previous_digest.as_ref() == Some(digest) {
                    imported.insert(file.to_path_buf(), asset_id.clone());
                    imported_digest.insert(digest.clone(), asset_id.clone());
                    return Ok(asset_id.clone());
                }
            }
        }
        if mode == BuildMode::Validate {
            return Ok(mint_asset_id());
        }
        let (asset_id, location) = riffra_host::stage_audio_import(&staged.library, file, name)?;
        staged.assets.push((asset_id.clone(), location));
        imported.insert(file.to_path_buf(), asset_id.clone());
        if let Some(digest) = digest {
            imported_digest.insert(digest, asset_id.clone());
        }
        Ok(asset_id)
    };
    for instrument in &plan.audio_instruments {
        let track_id = instrument_tracks
            .get(instrument)
            .and_then(|tracks| tracks.first())
            .ok_or_else(|| format!("audio instrument '{instrument}' has no track"))?
            .clone();
        for (section, specs) in &plan.audio_clips {
            let mut occurrence_number = 0;
            for occurrence in plan
                .sections
                .iter()
                .filter(|occurrence| occurrence.section == *section)
            {
                occurrence_number += 1;
                for spec in specs {
                    if spec.instrument != *instrument {
                        continue;
                    }
                    let id = ClipId::new(format!(
                        "score:audio:{}:{}:{occurrence_number}:{}",
                        score_id_component(instrument),
                        score_id_component(section),
                        score_id_component(&spec.id)
                    ))?;
                    let file = local_input_path(base, &spec.file)?;
                    let (rate, total) = riffra_host::read_wav_metadata(&file)
                        .map_err(|error| format!("{}: {error}", file.display()))?;
                    let frames = |seconds: f64| -> Result<u64, ImportError> {
                        (seconds * f64::from(rate)).round().to_u64().ok_or_else(|| {
                            ImportError::from(
                                "audio time exceeds the supported frame range".to_owned(),
                            )
                        })
                    };
                    let start = frames(spec.offset_seconds)?;
                    let duration = match spec.duration_seconds {
                        Some(seconds) => frames(seconds)?,
                        None => total.saturating_sub(start),
                    };
                    let name = format!("score-{instrument}-{}", spec.id);
                    let asset_id = asset_for_file(&file, &name)?;
                    clips.push(AudioClip {
                        id,
                        track_id: track_id.clone(),
                        asset_id,
                        start_tick: TimelineTick(plan.position_tick(occurrence, &spec.at)),
                        source_range: FrameRange {
                            start,
                            end: start + duration,
                        },
                        source_sample_rate: rate,
                        timeline_duration: FrameDuration {
                            frames: duration,
                            sample_rate: rate,
                        },
                        gain_db: spec.gain_db,
                        pan: spec.pan,
                        fade_in: FrameDuration {
                            frames: frames(spec.fade_in_seconds)?,
                            sample_rate: rate,
                        },
                        fade_out: FrameDuration {
                            frames: frames(spec.fade_out_seconds)?,
                            sample_rate: rate,
                        },
                        fade_shape: FadeShape::EqualPower,
                        loop_enabled: false,
                        muted: false,
                        name: spec.id.clone(),
                        recording_take_id: None,
                        take_variant: AudioTakeVariant::Raw,
                    });
                }
            }
        }
    }
    Ok(clips)
}

struct LaneAccumulator {
    target: AutomationTarget,
    interpolation: AutomationInterpolation,
    points: BTreeMap<u64, f64>,
}

fn automation_key(target: &AutomationTarget) -> String {
    match target {
        AutomationTarget::TrackMix {
            track_id,
            parameter,
        } => format!(
            "track:{track_id}:{}",
            match parameter {
                TrackMixParameter::Volume => "volume",
                TrackMixParameter::Pan => "pan",
            }
        ),
        AutomationTarget::BusMix { bus_id, parameter } => format!(
            "bus:{bus_id}:{}",
            match parameter {
                BusMixParameter::Gain => "gain",
                BusMixParameter::Pan => "pan",
            }
        ),
        AutomationTarget::MasterGain => "master:gain".to_owned(),
        AutomationTarget::SendLevel { send_id } => format!("send:{send_id}"),
        AutomationTarget::SidechainSendLevel { sidechain_send_id } => {
            format!("sidechain:{sidechain_send_id}")
        }
        AutomationTarget::DeviceParameter {
            device_id,
            parameter_id,
        } => format!("device:{device_id}:{parameter_id}"),
    }
}

/// Canonical structures that automation targets resolve against.
struct AutomationStructure<'a> {
    plan: &'a ScorePlan,
    resolved: &'a ScoreAutomationResolutionMap,
    unresolved: &'a BTreeSet<usize>,
    instrument_tracks: &'a BTreeMap<String, Vec<TrackId>>,
    kit_tracks: &'a BTreeMap<String, TrackId>,
    tracks: &'a [Track],
    mixer: &'a Mixer,
}

/// Maps one Score automation target to its canonical targets.
fn automation_targets(
    structure: &AutomationStructure<'_>,
    lane_index: usize,
    target: &score::production::mix::AutomationTarget,
) -> Result<Vec<AutomationTarget>, ImportError> {
    use score::production::mix::AutomationTarget as ScoreTarget;
    let plan = structure.plan;
    let resolved = structure.resolved;
    let instrument_tracks = structure.instrument_tracks;
    let kit_tracks = structure.kit_tracks;
    let tracks = structure.tracks;
    let mixer = structure.mixer;
    let path = format!("mix.automation[{lane_index}].target");
    let fail = |message: String| ImportError {
        details: plan.source_detail(&path, &message),
        message,
    };
    let track_ids = |owner: &score::production::mix::Owner| -> Option<Vec<TrackId>> {
        match owner {
            score::production::mix::Owner::Instrument(id) => instrument_tracks.get(id).cloned(),
            score::production::mix::Owner::Kit(id) => {
                kit_tracks.get(id).map(|track| vec![track.clone()])
            }
            _ => None,
        }
    };
    let bus_id = |id: &str| {
        plan.mix
            .as_ref()
            .and_then(|mix| mix.buses.get(id))
            .map(|bus| canonical_bus_id(bus.kind, id))
            .or_else(|| {
                mixer
                    .buses
                    .iter()
                    .find(|bus| bus.name == id)
                    .map(|bus| bus.id.clone())
            })
    };
    let parameter_id = |index: usize| {
        resolved
            .get(&index)
            .map(|resolved| resolved.parameter_id.clone())
    };
    let targets = match target {
        ScoreTarget::Track { owner, parameter } => {
            let ids = track_ids(owner)
                .ok_or_else(|| fail("automation track owner is not defined".to_owned()))?;
            let parameter = match parameter.as_str() {
                "volume" => TrackMixParameter::Volume,
                "pan" => TrackMixParameter::Pan,
                _ => return Err(fail("undefined track automation parameter".to_owned())),
            };
            ids.into_iter()
                .map(|track_id| AutomationTarget::TrackMix {
                    track_id,
                    parameter,
                })
                .collect()
        }
        ScoreTarget::Bus { id, parameter } => {
            let bus_id =
                bus_id(id).ok_or_else(|| fail("automation bus is not defined".to_owned()))?;
            let parameter = match parameter.as_str() {
                "gain" => BusMixParameter::Gain,
                "pan" => BusMixParameter::Pan,
                _ => return Err(fail("undefined bus automation parameter".to_owned())),
            };
            vec![AutomationTarget::BusMix { bus_id, parameter }]
        }
        ScoreTarget::Master => vec![AutomationTarget::MasterGain],
        ScoreTarget::Send { instrument, bus } => {
            let track_ids = instrument_tracks
                .get(instrument)
                .cloned()
                .or_else(|| kit_tracks.get(instrument).map(|track| vec![track.clone()]))
                .ok_or_else(|| fail("automation send source is not defined".to_owned()))?;
            let bus_id =
                bus_id(bus).ok_or_else(|| fail("automation send bus is not defined".to_owned()))?;
            let matching = mixer
                .sends
                .iter()
                .filter(|send| track_ids.contains(&send.track_id) && send.return_bus_id == bus_id)
                .collect::<Vec<_>>();
            if matching.is_empty() {
                return Err(fail("automation send is not defined".to_owned()));
            }
            matching
                .into_iter()
                .map(|send| AutomationTarget::SendLevel {
                    send_id: send.id.clone(),
                })
                .collect()
        }
        ScoreTarget::Sidechain { from, to } => {
            let ids = if let Some(track) = kit_tracks.get(from) {
                vec![track.clone()]
            } else {
                instrument_tracks
                    .get(from)
                    .ok_or_else(|| fail("automation sidechain source is not defined".to_owned()))?
                    .clone()
            };
            let target = effect_device_id_for(to)?;
            ids.iter()
                .filter_map(|track_id| {
                    mixer.sidechain_sends.iter().find(|send| {
                        send.source_track_id == *track_id && send.target_device_id == target
                    })
                })
                .map(|send| AutomationTarget::SidechainSendLevel {
                    sidechain_send_id: send.id.clone(),
                })
                .collect()
        }
        ScoreTarget::Effect { effect, .. } => {
            let parameter_id = parameter_id(lane_index)
                .ok_or_else(|| fail("plugin parameter was not resolved".to_owned()))?;
            vec![AutomationTarget::DeviceParameter {
                device_id: effect_device_id_for(effect)?,
                parameter_id,
            }]
        }
        ScoreTarget::Source { instrument, .. } => {
            let parameter_id = parameter_id(lane_index)
                .ok_or_else(|| fail("plugin parameter was not resolved".to_owned()))?;
            let ids = instrument_tracks
                .get(instrument)
                .ok_or_else(|| fail("automation source is not defined".to_owned()))?;
            ids.iter()
                .filter_map(|track_id| {
                    tracks
                        .iter()
                        .find(|track| track.id == *track_id)
                        .and_then(|track| track.instrument.as_ref())
                })
                .map(|instrument| AutomationTarget::DeviceParameter {
                    device_id: instrument.id.clone(),
                    parameter_id: parameter_id.clone(),
                })
                .collect()
        }
    };
    Ok(targets)
}

fn effect_device_id_for(
    effect: &score::production::mix::EffectRef,
) -> Result<DeviceId, ImportError> {
    match &effect.owner {
        score::production::mix::Owner::Instrument(id) => {
            effect_device_id(&owner_instrument(id), &effect.id)
        }
        score::production::mix::Owner::Kit(id) => effect_device_id(&owner_kit(id), &effect.id),
        score::production::mix::Owner::Bus(id) => effect_device_id(&owner_bus(id), &effect.id),
        score::production::mix::Owner::Master => effect_device_id("master", &effect.id),
    }
}

/// Builds explicit Score automation.
fn build_automation(
    structure: &AutomationStructure<'_>,
    previous: Option<&CreativeSession>,
) -> Result<Vec<AutomationLane>, ImportError> {
    let plan = structure.plan;
    let resolved = structure.resolved;
    let mut lanes = BTreeMap::<String, LaneAccumulator>::new();
    if let Some(mix) = &plan.mix {
        for (index, automation) in mix.automation.iter().enumerate() {
            if structure.unresolved.contains(&index) {
                continue;
            }
            let targets = automation_targets(structure, index, &automation.target)?;
            let values = resolved
                .get(&index)
                .map(|resolved| resolved.values.as_slice());
            let interpolation = match automation.interpolation {
                score::production::mix::Interpolation::Linear => AutomationInterpolation::Linear,
                score::production::mix::Interpolation::Step => AutomationInterpolation::Step,
            };
            for (occurrence_index, occurrence) in plan
                .sections
                .iter()
                .filter(|occurrence| occurrence.section == automation.section)
                .enumerate()
            {
                if automation
                    .occurrence
                    .is_some_and(|number| number != occurrence_index + 1)
                {
                    continue;
                }
                for (point_index, point) in automation.points.iter().enumerate() {
                    let tick = plan.position_tick(occurrence, &point.at);
                    let value = match values {
                        Some(values) => *values.get(point_index).ok_or_else(|| ImportError {
                            details: plan.source_detail(
                                &format!("mix.automation[{index}].points[{point_index}]"),
                                "automation value was not resolved",
                            ),
                            message: "automation value was not resolved".to_owned(),
                        })?,
                        None => match &point.value {
                            score::production::ParameterValue::Number(value) => *value,
                            score::production::ParameterValue::Text(_)
                            | score::production::ParameterValue::Bool(_) => {
                                let message =
                                    "the parameter value requires a resolved target".to_owned();
                                return Err(ImportError {
                                    details: plan.source_detail(
                                        &format!("mix.automation[{index}].points[{point_index}]"),
                                        &message,
                                    ),
                                    message,
                                });
                            }
                        },
                    };
                    for target in &targets {
                        let key = automation_key(target);
                        let entry = lanes.entry(key).or_insert_with(|| LaneAccumulator {
                            target: target.clone(),
                            interpolation,
                            points: BTreeMap::new(),
                        });
                        if entry.interpolation != interpolation {
                            return Err(ImportError {
                                details: plan.source_detail(
                                    &format!("mix.automation[{index}].interpolation"),
                                    "automation for the same target must use one interpolation",
                                ),
                                message:
                                    "automation for the same target must use one interpolation"
                                        .to_owned(),
                            });
                        }
                        if let Some(previous) = entry.points.insert(tick, value)
                            && previous.to_bits() != value.to_bits()
                        {
                            let message =
                                "conflicting automation values at the same tick".to_owned();
                            return Err(ImportError {
                                details: plan.source_detail(
                                    &format!("mix.automation[{index}].points[{point_index}]"),
                                    &message,
                                ),
                                message,
                            });
                        }
                    }
                }
            }
        }
    }
    let mut result = Vec::with_capacity(lanes.len());
    for (key, accumulator) in lanes {
        let previous_lane = previous.and_then(|session| {
            session
                .arrangement
                .automation_lanes
                .iter()
                .find(|lane| lane.target == accumulator.target)
        });
        let lane_id = match previous_lane {
            Some(lane) => lane.id.clone(),
            None => AutomationLaneId::new(format!("score:automation:{key}"))?,
        };
        let points = accumulator
            .points
            .into_iter()
            .map(|(tick, value)| AutomationPoint {
                id: previous_lane
                    .and_then(|lane| lane.points.iter().find(|point| point.tick.0 == tick))
                    .map_or_else(|| format!("{lane_id}:{tick}"), |point| point.id.clone()),
                tick: TimelineTick(tick),
                value,
            })
            .collect();
        result.push(AutomationLane {
            id: lane_id,
            target: accumulator.target,
            interpolation: accumulator.interpolation,
            points,
        });
    }
    Ok(result)
}

fn targets_track(target: &AutomationTarget, track_ids: &BTreeSet<TrackId>) -> bool {
    match target {
        AutomationTarget::TrackMix { track_id, .. } => track_ids.contains(track_id),
        AutomationTarget::DeviceParameter { device_id, .. } => {
            device_id.as_str().starts_with("score:")
        }
        AutomationTarget::BusMix { bus_id, .. } => bus_id.starts_with("score:bus:"),
        AutomationTarget::SendLevel { send_id } => send_id.as_str().starts_with("score:send:"),
        AutomationTarget::SidechainSendLevel { sidechain_send_id } => {
            sidechain_send_id.as_str().starts_with("score:sidechain:")
        }
        AutomationTarget::MasterGain => true,
    }
}

/// Claims one previous Score track matching a semantic key.
fn claim_track<'a>(
    previous: &[&'a Track],
    claimed: &mut BTreeSet<TrackId>,
    predicate: impl Fn(&Track) -> bool,
) -> Option<&'a Track> {
    previous
        .iter()
        .copied()
        .find(|track| !claimed.contains(&track.id) && predicate(track))
        .inspect(|track| {
            claimed.insert(track.id.clone());
        })
}

/// Builds a VST3 instrument, keeping the previous device when the plugin
/// matches. The caller assigns the device id of a new instrument.
fn vst3_instrument(
    plugin: &plugin_source::ResolvedPlugin,
    previous: Option<&Track>,
) -> Result<(TrackInstrument, bool), ImportError> {
    let reused = previous
        .and_then(|track| track.instrument.as_ref())
        .and_then(TrackInstrument::as_vst3)
        .is_some_and(|existing| {
            existing.path == plugin.plugin.path
                && existing.plugin_identifier == plugin.plugin.plugin_identifier
        });
    let mut instrument = if reused {
        previous
            .and_then(|track| track.instrument.clone())
            .expect("a reused instrument exists")
    } else {
        TrackInstrument::vst3(
            DeviceId::new("score:instrument")?,
            plugin.name.clone(),
            plugin.plugin.path.clone(),
        )?
    };
    match &mut instrument.source {
        TrackInstrumentSource::Vst3(state) => *state = plugin.plugin.clone(),
        TrackInstrumentSource::Internal { .. } => {
            unreachable!("VST3 instrument source was created or reused")
        }
    }
    Ok((instrument, reused))
}

/// Creates one full-length MIDI clip from expanded Score events.
fn midi_clip<'a>(
    previous: Option<&MidiClip>,
    name: &str,
    track_id: &TrackId,
    duration_ticks: u64,
    events: &[MusicalEvent],
    controls: impl Iterator<Item = &'a score::PerformanceControl>,
    velocity_map: Option<&[(u8, u8)]>,
) -> Result<MidiClip, ImportError> {
    let clip_id = ClipId::new(format!("score:clip:{}", riffra_core::new_instance_id()))?;
    let mut clip = previous.cloned().unwrap_or_else(|| MidiClip {
        id: clip_id,
        name: name.to_owned(),
        track_id: track_id.clone(),
        asset_id: None,
        start_tick: TimelineTick(0),
        duration_ticks,
        notes: Vec::new(),
        events: Vec::new(),
        instrument_control_events: Vec::new(),
        muted: false,
        loop_enabled: false,
        recording_take_id: None,
    });
    clip.name = name.to_owned();
    clip.track_id = track_id.clone();
    clip.start_tick = TimelineTick(0);
    clip.duration_ticks = duration_ticks;
    clip.notes.clear();
    clip.events.clear();
    clip.instrument_control_events.clear();
    let (ending, starting): (Vec<_>, Vec<_>) =
        controls.partition(|control| control.ends_earlier_control());
    let starting_base = ending.len() + events.len();
    for (order, event) in events.iter().enumerate() {
        let control = match event {
            MusicalEvent::Note {
                tick,
                duration_ticks,
                note,
                velocity,
            } => {
                clip.notes.push(MidiNote {
                    lyric: None,
                    id: format!("{}:{order}", clip.id),
                    note: *note,
                    start_tick: TimelineTick(*tick),
                    duration_ticks: *duration_ticks,
                    velocity: mapped_velocity(velocity_map, *velocity),
                    channel: 1,
                });
                continue;
            }
            MusicalEvent::SustainPedal { tick, down } => (
                *tick,
                InstrumentControlEventKind::SustainPedal { down: *down },
            ),
            MusicalEvent::PitchBend { tick, value } => (
                *tick,
                InstrumentControlEventKind::PitchBend { value: *value },
            ),
            MusicalEvent::ModWheel { tick, value } => (
                *tick,
                InstrumentControlEventKind::ModWheel { value: *value },
            ),
            MusicalEvent::Aftertouch { tick, value } => (
                *tick,
                InstrumentControlEventKind::Aftertouch { value: *value },
            ),
            MusicalEvent::ParameterChange {
                tick,
                parameter,
                native_value,
            } => (
                *tick,
                InstrumentControlEventKind::ParameterChange {
                    parameter: parameter.clone(),
                    native_value: *native_value,
                },
            ),
            MusicalEvent::ParameterRamp {
                tick,
                duration_ticks,
                parameter,
                from_value,
                to_value,
            } => (
                *tick,
                InstrumentControlEventKind::ParameterRamp {
                    parameter: parameter.clone(),
                    from_value: *from_value,
                    to_value: *to_value,
                    duration_ticks: *duration_ticks,
                },
            ),
        };
        clip.instrument_control_events.push(InstrumentControlEvent {
            id: format!("{}:{order}", clip.id),
            tick: TimelineTick(control.0),
            source_order: source_order(ending.len() + order)?,
            kind: control.1,
        });
    }
    let controls = ending
        .into_iter()
        .enumerate()
        .chain((starting_base..).zip(starting));
    for (order, control) in controls {
        clip.instrument_control_events.push(InstrumentControlEvent {
            id: format!("{}:control:{order}", clip.id),
            tick: TimelineTick(control.tick),
            source_order: source_order(order)?,
            kind: match control.kind {
                score::PerformanceControlKind::KeySwitch { note, mode, down } => {
                    InstrumentControlEventKind::KeySwitch { note, mode, down }
                }
                score::PerformanceControlKind::ControlChange { number, value } => {
                    InstrumentControlEventKind::ControlChange { number, value }
                }
            },
        });
    }
    Ok(clip)
}

fn source_order(order: usize) -> Result<u32, ImportError> {
    Ok(u32::try_from(order).map_err(|_| "too many score events".to_string())?)
}

/// Applies a monotonic Score velocity map once to one expanded note.
fn mapped_velocity(map: Option<&[(u8, u8)]>, velocity: u8) -> u8 {
    let Some(map) = map else {
        return velocity;
    };
    let value = f64::from(velocity);
    for pair in map.windows(2) {
        let [(input_a, output_a), (input_b, output_b)] = [pair[0], pair[1]];
        if velocity <= input_b {
            if input_b == input_a {
                return output_b.clamp(1, 127);
            }
            let t = (value - f64::from(input_a)) / f64::from(input_b - input_a);
            let mapped = f64::from(output_a) + t * f64::from(output_b - output_a);
            return mapped.round().clamp(1.0, 127.0) as u8;
        }
    }
    map.last()
        .map_or(velocity, |(_, output)| (*output).clamp(1, 127))
}

fn score_id_component(value: &str) -> String {
    value.replace('%', "%25").replace(':', "%3A")
}

/// Builds the id of one Score object of `kind`, numbered from the second lane
/// of an instrument on.
fn score_lane_id(kind: &str, id: &str, lane: u32) -> String {
    let id = score_id_component(id);
    if lane == 1 {
        format!("score:{kind}:{id}")
    } else {
        format!("score:{kind}:{id}:{lane}")
    }
}

/// Builds the track id of one Score lane.
fn score_track_id(id: &str, lane: u32) -> Result<TrackId, ImportError> {
    Ok(TrackId::new(score_lane_id("track", id, lane))?)
}

/// Builds the source device id of one Score lane.
fn score_source_id(id: &str, lane: u32) -> Result<DeviceId, ImportError> {
    Ok(DeviceId::new(format!(
        "{}:source",
        score_lane_id("device", id, lane)
    ))?)
}

/// The ids reserved for one new Score lane.
struct LaneIds {
    track: TrackId,
    source: DeviceId,
}

/// Reserves the ids the Score import creates, keeping the ids the previous
/// revision already holds.
struct ScoreIds {
    tracks: BTreeSet<TrackId>,
    devices: BTreeSet<DeviceId>,
}

impl ScoreIds {
    /// Collects the ids of the tracks the Score pairs with the previous
    /// revision and of their devices.
    fn kept(claims: &BTreeMap<usize, &Track>) -> Self {
        let mut ids = Self {
            tracks: BTreeSet::new(),
            devices: BTreeSet::new(),
        };
        for track in claims.values() {
            ids.tracks.insert(track.id.clone());
            if let Some(instrument) = &track.instrument {
                ids.devices.insert(instrument.id.clone());
            }
        }
        ids
    }

    /// Reserves the track and source device ids of one new lane, numbered up
    /// while either id stays in use.
    fn lane(&mut self, instrument: &str) -> Result<LaneIds, ImportError> {
        let mut number = 1;
        loop {
            let track = score_track_id(instrument, number)?;
            let source = score_source_id(instrument, number)?;
            if !self.tracks.contains(&track) && !self.devices.contains(&source) {
                self.tracks.insert(track.clone());
                self.devices.insert(source.clone());
                return Ok(LaneIds { track, source });
            }
            number += 1;
        }
    }

    /// Reserves the source device id of one lane that keeps its track but
    /// replaces its device, whose id becomes free again.
    fn replace_source(
        &mut self,
        replaced: Option<&TrackInstrument>,
        instrument: &str,
    ) -> Result<DeviceId, ImportError> {
        if let Some(replaced) = replaced {
            self.devices.remove(&replaced.id);
        }
        let mut number = 1;
        loop {
            let source = score_source_id(instrument, number)?;
            if !self.devices.contains(&source) {
                self.devices.insert(source.clone());
                return Ok(source);
            }
            number += 1;
        }
    }
}

/// Finds the ID of the Track `name` refers to: that ID itself, or the
/// instrument or kit in the Score, with `:2` and so on for its later lanes.
pub fn resolve_track<'a>(arrangement: &'a Arrangement, name: &str) -> Option<&'a str> {
    let mut ids = arrangement.tracks.iter().map(|track| track.id.as_str());
    ids.clone()
        .find(|id| *id == name)
        .or_else(|| ids.find(|id| id.strip_prefix("score:track:") == Some(name)))
}

/// Finds the ID of the Bus `name` refers to: that ID itself, or the Bus in the
/// Score.
pub fn resolve_bus<'a>(arrangement: &'a Arrangement, name: &str) -> Option<&'a str> {
    let mut ids = arrangement.mixer.buses.iter().map(|bus| bus.id.as_str());
    ids.clone().find(|id| *id == name).or_else(|| {
        ids.find(|id| {
            id.strip_prefix("score:bus:")
                .and_then(|id| id.split_once(':'))
                .is_some_and(|(_kind, id)| id == name)
        })
    })
}

fn canonical_bus_id(kind: score::production::mix::BusKind, id: &str) -> String {
    format!(
        "score:bus:{}:{}",
        match kind {
            score::production::mix::BusKind::Group => "group",
            score::production::mix::BusKind::Return => "return",
        },
        score_id_component(id)
    )
}

fn owner_instrument(id: &str) -> String {
    format!("instrument:{}", score_id_component(id))
}

fn owner_kit(id: &str) -> String {
    format!("kit:{}", score_id_component(id))
}

fn owner_bus(id: &str) -> String {
    format!("bus:{}", score_id_component(id))
}

fn effect_device_id(owner: &str, id: &str) -> Result<DeviceId, ImportError> {
    Ok(DeviceId::new(format!(
        "score:device:{owner}:effect:{}",
        score_id_component(id)
    ))?)
}

/// Builds one ordered effect chain from resolved production effects.
fn effect_chain(
    plan: &ScorePlan,
    production: &ResolvedProductionMap,
    owner: &str,
    field: &str,
    effects: &[score::production::EffectSpec],
) -> Result<Vec<EffectDevice>, ImportError> {
    let mut chain = Vec::with_capacity(effects.len());
    for (index, effect) in effects.iter().enumerate() {
        let key = format!("{field}[{index}]");
        let bypassed = effect.bypassed.unwrap_or(false);
        let device_id = effect_device_id(owner, &effect.id)?;
        let device = match production.get(&key) {
            Some(ResolvedProduction::Vst3Effect { plugin, bypassed }) => EffectDevice {
                id: device_id,
                name: plugin.name.clone(),
                bypassed: *bypassed,
                source: riffra_core::EffectDeviceSource::Vst3(plugin.plugin.clone()),
            },
            Some(ResolvedProduction::NativeEffect {
                effect_type,
                params,
                ..
            }) => {
                let mut device = EffectDevice::internal(
                    device_id,
                    InternalEffectCatalog::display_name(*effect_type).into(),
                    InternalEffect {
                        effect_type: *effect_type,
                        params: params.clone(),
                    },
                )
                .map_err(|message| ImportError {
                    details: plan.source_detail(&key, &message),
                    message,
                })?;
                device.bypassed = bypassed;
                device
            }
            _ => {
                let message = format!("effect {key} was not resolved");
                return Err(ImportError {
                    details: plan.source_detail(&key, &message),
                    message,
                });
            }
        };
        chain.push(device);
    }
    Ok(chain)
}

/// Attaches Score-owned effect chains to their owning tracks.
fn attach_track_effects(
    plan: &ScorePlan,
    production: &ResolvedProductionMap,
    tracks: &mut [Track],
    instrument_tracks: &BTreeMap<String, Vec<TrackId>>,
    kit_tracks: &BTreeMap<String, TrackId>,
) -> Result<(), ImportError> {
    for (id, effects) in &plan.production_effects {
        let (owner, field, track_ids) = if let Some(track_ids) = instrument_tracks.get(id) {
            (
                owner_instrument(id),
                format!("instruments.{id}.effects"),
                track_ids.clone(),
            )
        } else {
            let track_id = kit_tracks
                .get(id)
                .ok_or_else(|| format!("effect owner '{id}' has no track"))?;
            (
                owner_kit(id),
                format!("kits.{id}.effects"),
                vec![track_id.clone()],
            )
        };
        if track_ids.len() > 1 && !effects.is_empty() {
            let message = "effects on a multi-lane instrument have no single owner".to_owned();
            return Err(ImportError {
                details: plan.source_detail(&field, &message),
                message,
            });
        }
        let chain = effect_chain(plan, production, &owner, &field, effects)?;
        if let Some(track) = tracks.iter_mut().find(|track| track.id == track_ids[0]) {
            track.effects = chain;
        }
    }
    for (id, kit) in &plan.kits {
        let track_id = kit_tracks
            .get(id)
            .ok_or_else(|| format!("kit '{id}' has no track"))?;
        let chain = effect_chain(
            plan,
            production,
            &owner_kit(id),
            &format!("kits.{id}.effects"),
            &kit.effects,
        )?;
        if let Some(track) = tracks.iter_mut().find(|track| track.id == *track_id) {
            track.effects = chain;
        }
    }
    Ok(())
}

/// Builds the mixer, routing, and sidechains owned by the Score.
fn build_mixer(
    plan: &ScorePlan,
    production: &ResolvedProductionMap,
    previous: Option<&CreativeSession>,
    tracks: &mut [Track],
    instrument_tracks: &BTreeMap<String, Vec<TrackId>>,
    kit_tracks: &BTreeMap<String, TrackId>,
) -> Result<Mixer, ImportError> {
    let empty = score::production::mix::Mix::default();
    let mix = plan.mix.as_ref().unwrap_or(&empty);
    let mut buses = BTreeMap::<String, MixBus>::new();
    let mut bus_ids = BTreeMap::<String, String>::new();
    for (id, bus) in &mix.buses {
        let canonical = canonical_bus_id(bus.kind, id);
        buses.insert(
            canonical.clone(),
            MixBus {
                id: canonical.clone(),
                name: id.clone(),
                kind: match bus.kind {
                    score::production::mix::BusKind::Group => MixBusKind::Group,
                    score::production::mix::BusKind::Return => MixBusKind::Return,
                },
                gain_db: bus.gain_db,
                pan: bus.pan,
                pan_law: PanLaw::LinearBalance,
                effects: effect_chain(
                    plan,
                    production,
                    &owner_bus(id),
                    &format!("mix.buses.{id}.effects"),
                    &bus.effects,
                )?,
            },
        );
        bus_ids.insert(id.clone(), canonical);
    }
    if let Some(previous) = previous {
        for bus in &previous.arrangement.mixer.buses {
            if bus.id.starts_with("score:bus:") {
                continue;
            }
            buses.insert(bus.id.clone(), bus.clone());
            bus_ids
                .entry(bus.name.clone())
                .or_insert_with(|| bus.id.clone());
        }
    }
    let mut sends = Vec::new();
    for track in tracks
        .iter_mut()
        .filter(|track| track.score_instrument.is_some())
    {
        let Some((score_id, _)) = score_track_identity(plan, track) else {
            continue;
        };
        let Some(track_mix) = mix.tracks.get(&score_id) else {
            track.output_bus_id = None;
            continue;
        };
        track.output_bus_id = track_mix.output.as_deref().and_then(|output| {
            if output == "master" {
                None
            } else {
                bus_ids.get(output).cloned()
            }
        });
        for (bus, send) in &track_mix.sends {
            let Some(return_bus_id) = bus_ids.get(bus) else {
                continue;
            };
            sends.push(Send {
                id: SendId::new(format!("score:send:{}:{return_bus_id}", track.id))?,
                track_id: track.id.clone(),
                return_bus_id: return_bus_id.clone(),
                level_db: send.level_db,
                position: match send.position {
                    score::production::mix::SendPosition::Pre => SendPosition::PreFader,
                    score::production::mix::SendPosition::Post => SendPosition::PostFader,
                },
                enabled: send.enabled,
            });
        }
    }
    let master_effects = effect_chain(
        plan,
        production,
        "master",
        "mix.master.effects",
        &mix.master_effects,
    )?;
    let previous_score_tracks = previous
        .map(|previous| {
            previous
                .arrangement
                .tracks
                .iter()
                .filter(|track| track.score_instrument.is_some())
                .map(|track| track.id.clone())
                .collect::<BTreeSet<_>>()
        })
        .unwrap_or_default();
    let mut all_track_ids = tracks
        .iter()
        .map(|track| track.id.clone())
        .collect::<BTreeSet<_>>();
    let mut all_effect_ids = tracks
        .iter()
        .flat_map(|track| &track.effects)
        .chain(buses.values().flat_map(|bus| &bus.effects))
        .chain(&master_effects)
        .map(|effect| effect.id.clone())
        .collect::<BTreeSet<_>>();
    if let Some(previous) = previous {
        all_track_ids.extend(
            previous
                .arrangement
                .tracks
                .iter()
                .filter(|track| track.score_instrument.is_none())
                .map(|track| track.id.clone()),
        );
        all_effect_ids.extend(
            previous
                .arrangement
                .tracks
                .iter()
                .filter(|track| track.score_instrument.is_none())
                .flat_map(|track| &track.effects)
                .map(|effect| effect.id.clone()),
        );
        let bus_ids = buses.keys().cloned().collect::<BTreeSet<_>>();
        for send in &previous.arrangement.mixer.sends {
            if send.id.as_str().starts_with("score:send:")
                || previous_score_tracks.contains(&send.track_id)
                || !all_track_ids.contains(&send.track_id)
                || !bus_ids.contains(&send.return_bus_id)
            {
                continue;
            }
            sends.push(send.clone());
        }
    }
    let mut sidechain_sends = Vec::new();
    for route in &mix.sidechain {
        let source_tracks = if let Some(track) = kit_tracks.get(&route.from) {
            vec![track.clone()]
        } else if let Some(tracks) = instrument_tracks.get(&route.from) {
            tracks.clone()
        } else {
            let message = format!("undefined sidechain source '{}'", route.from);
            return Err(ImportError {
                details: plan.source_detail("mix.sidechain", &message),
                message,
            });
        };
        let target = match &route.to.owner {
            score::production::mix::Owner::Instrument(id) => {
                effect_device_id(&owner_instrument(id), &route.to.id)?
            }
            score::production::mix::Owner::Kit(id) => {
                effect_device_id(&owner_kit(id), &route.to.id)?
            }
            score::production::mix::Owner::Bus(id) => {
                effect_device_id(&owner_bus(id), &route.to.id)?
            }
            score::production::mix::Owner::Master => effect_device_id("master", &route.to.id)?,
        };
        for source in source_tracks {
            sidechain_sends.push(SidechainSend {
                id: SidechainSendId::new(format!("score:sidechain:{source}:{target}"))?,
                source_track_id: source,
                target_device_id: target.clone(),
                level_db: route.send.level_db,
                position: match route.send.position {
                    score::production::mix::SendPosition::Pre => SendPosition::PreFader,
                    score::production::mix::SendPosition::Post => SendPosition::PostFader,
                },
                enabled: route.send.enabled,
            });
        }
    }
    if let Some(previous) = previous {
        for send in &previous.arrangement.mixer.sidechain_sends {
            if send.id.as_str().starts_with("score:sidechain:")
                || previous_score_tracks.contains(&send.source_track_id)
                || !all_track_ids.contains(&send.source_track_id)
                || !all_effect_ids.contains(&send.target_device_id)
            {
                continue;
            }
            sidechain_sends.push(send.clone());
        }
    }
    Ok(Mixer {
        master_effects,
        buses: buses.into_values().collect(),
        sends,
        sidechain_sends,
    })
}

/// Pairs previous Score tracks with new lanes, preferring exact lane keys.
fn match_tracks<'a>(plan: &ScorePlan, previous: &[&'a Track]) -> BTreeMap<usize, &'a Track> {
    let mut claims = BTreeMap::new();
    let mut claimed = BTreeSet::new();
    for (index, lane) in plan.lanes.iter().enumerate() {
        if let Some(track) = previous.iter().find(|track| {
            !claimed.contains(&track.id)
                && track.kind == TrackKind::Instrument
                && track.score_instrument.as_deref() == Some(lane.id.as_str())
                && track.gain_db.to_bits() == lane.gain_db.to_bits()
        }) {
            claimed.insert(track.id.clone());
            claims.insert(index, *track);
        }
    }
    for (index, lane) in plan.lanes.iter().enumerate() {
        if claims.contains_key(&index) {
            continue;
        }
        let remaining_lanes = plan
            .lanes
            .iter()
            .enumerate()
            .filter(|(other, lane)| !claims.contains_key(other) && lane.id == plan.lanes[index].id)
            .count();
        let remaining_tracks = previous
            .iter()
            .filter(|track| {
                !claimed.contains(&track.id)
                    && track.kind == TrackKind::Instrument
                    && track.score_instrument.as_deref() == Some(lane.id.as_str())
            })
            .collect::<Vec<_>>();
        if remaining_lanes == 1
            && let [track] = remaining_tracks.as_slice()
        {
            claimed.insert(track.id.clone());
            claims.insert(index, *track);
        }
    }
    claims
}

/// Reports whether an existing instrument assignment still matches its source.
fn compatible(
    instrument: &TrackInstrument,
    source: &Source,
    store: &UserInstrumentStore,
) -> Result<bool, ImportError> {
    match &instrument.source {
        TrackInstrumentSource::Internal {
            definition_json,
            resource: InternalInstrumentResource::BuiltInPreset { preset_id },
        } => Ok(source.built_in.as_ref().is_some_and(|built_in| {
            built_in.preset_id == *preset_id && built_in.definition_json == *definition_json
        })),
        TrackInstrumentSource::Internal {
            resource: InternalInstrumentResource::UserSnapshot { snapshot_id, .. },
            ..
        } => Ok(source.built_in.is_none()
            && store
                .snapshot_matches(snapshot_id, &source.definition)
                .map_err(ImportError::from)?),
        TrackInstrumentSource::Vst3(_) => Ok(false),
    }
}

/// Builds the instrument assignment for one resolved source.
fn assigned(
    source: &Source,
    store: &UserInstrumentStore,
    staged: &mut StagedResources,
    mode: BuildMode,
    assignments: &mut BTreeMap<PathBuf, TrackInstrument>,
) -> Result<TrackInstrument, ImportError> {
    if let Some(instrument) = assignments.get(&source.definition) {
        return Ok(instrument.clone());
    }
    let instance_id = DeviceId::new("score:instrument")?;
    let instrument = if let Some(built_in) = &source.built_in {
        TrackInstrument::built_in(
            instance_id,
            source.name.clone(),
            built_in.preset_id.clone(),
            built_in.definition_json.clone(),
        )?
    } else if mode == BuildMode::Validate {
        let definition_json = std::fs::read_to_string(&source.definition)
            .map_err(|error| format!("instrument definition could not be read: {error}"))?;
        TrackInstrument::user_snapshot(
            instance_id,
            source.name.clone(),
            format!("user:{}", riffra_core::new_instance_id()),
            riffra_core::new_instance_id(),
            definition_json,
        )?
    } else {
        let snapshot = store.snapshot_definition(&source.definition)?;
        staged.snapshots.insert(snapshot.package_root.clone());
        TrackInstrument::user_snapshot(
            instance_id,
            source.name.clone(),
            format!("user:{}", riffra_core::new_instance_id()),
            snapshot.snapshot_id,
            snapshot.definition_json,
        )?
    };
    assignments.insert(source.definition.clone(), instrument.clone());
    Ok(instrument)
}

/// Validates the playable content of a resolved Score against its sources.
fn validate_performance(
    plan: &ScorePlan,
    sources: &BTreeMap<String, Source>,
    mode: BuildMode,
) -> Result<(), ImportError> {
    for (id, spec) in &plan.instruments {
        if is_production_instrument(plan, id) || sources.contains_key(id) {
            continue;
        }
        if mode == BuildMode::Stage {
            let field = format!("instruments.{id}");
            let message =
                "expected exactly one of preset, definition, or external: true".to_owned();
            return Err(ImportError {
                details: plan.source_detail(&field, &message),
                message,
            });
        }
        if spec.get("audio_input").is_some() {
            let field = format!("instruments.{id}.audio_input");
            return Err(ImportError {
                message: format!("instrument '{id}' audio input does not match its source routes"),
                details: plan.source_detail(&field, "audio input mismatch"),
            });
        }
    }
    for (id, source) in sources {
        let spec = &plan.instruments[id];
        let required_channels = source.report["external_audio"]["required_input_channels"]
            .as_u64()
            .unwrap_or(0);
        let routed = spec["audio_input"]
            .as_str()
            .is_some_and(|input| plan.instruments.contains_key(input));
        if (required_channels > 0) != routed {
            let field = format!("instruments.{id}.audio_input");
            return Err(ImportError {
                message: format!("instrument '{id}' audio input does not match its source routes"),
                details: plan.source_detail(&field, "audio input mismatch"),
            });
        }
    }
    for lane in &plan.lanes {
        if mode == BuildMode::Stage
            && plan
                .instruments
                .get(&lane.id)
                .is_some_and(|spec| spec.get("trigger_note_midi").is_none())
            && let Some(origin) = lane.sources.iter().find(|origin| origin.trigger)
        {
            let message = format!(
                "instrument `{}` requires `instruments.{}.trigger_note_midi` (MIDI 0..127) for a trigger at score quarter {}",
                lane.id, lane.id, origin.at_quarters
            );
            return Err(ImportError {
                details: plan.source_detail(&origin.path, &message),
                message,
            });
        }
        if is_production_instrument(plan, &lane.id) {
            for (index, event) in lane.pattern.events.iter().enumerate() {
                if matches!(
                    event,
                    MusicalEvent::ParameterChange { .. } | MusicalEvent::ParameterRamp { .. }
                ) {
                    let message = "Sonalloy instrument parameter events cannot target a production VST3; use mix automation".to_owned();
                    let path = lane
                        .sources
                        .get(index)
                        .map_or("", |source| source.path.as_str());
                    return Err(ImportError {
                        details: plan.source_detail(path, &message),
                        message,
                    });
                }
            }
            continue;
        }
        let Some(source) = sources.get(&lane.id) else {
            for (order, event) in lane.pattern.events.iter().enumerate() {
                if let MusicalEvent::ParameterChange { parameter, .. }
                | MusicalEvent::ParameterRamp { parameter, .. } = event
                {
                    let path = lane
                        .sources
                        .get(order)
                        .map_or_else(String::new, |source| source.path.clone());
                    let message = format!("unknown instrument parameter '{parameter}'");
                    return Err(ImportError {
                        details: plan.source_detail(&path, &message),
                        message,
                    });
                }
            }
            continue;
        };
        for (order, event) in lane.pattern.events.iter().enumerate() {
            let path = lane
                .sources
                .get(order)
                .map_or_else(String::new, |source| source.path.clone());
            let result = match event {
                MusicalEvent::Note { note, velocity, .. } => {
                    validate_note(&source.report, *note, *velocity)
                }
                MusicalEvent::ParameterChange {
                    parameter,
                    native_value,
                    ..
                } => validate_parameter(&source.report, parameter, &[*native_value]),
                MusicalEvent::ParameterRamp {
                    parameter,
                    from_value,
                    to_value,
                    ..
                } => validate_parameter(&source.report, parameter, &[*from_value, *to_value]),
                _ => Ok(()),
            };
            if let Err(message) = result {
                return Err(ImportError {
                    details: plan.source_detail(&path, &message),
                    message,
                });
            }
        }
    }
    Ok(())
}

fn harmony_events(plan: &ScorePlan) -> Result<Vec<HarmonyEvent>, ImportError> {
    let mut events = Vec::new();
    for (section_index, section) in plan.sections.iter().enumerate() {
        let path = format!("sections.{}.chords", section.section);
        let tonic = MusicalNoteName::new(&section.tonic).map_err(|error| error.to_string())?;
        for (index, change) in section.chords.iter().enumerate() {
            let Some(chord) = syntax::chord(&change.chord).map_err(|error| error.to_string())?
            else {
                continue;
            };
            let spell = |base: MusicalNoteName, degree: u8, semitones: i32| {
                MusicalNoteName::from_interval(
                    base,
                    degree,
                    u8::try_from(semitones.rem_euclid(12)).expect("a pitch class fits a u8"),
                )
            };
            let spelling_error = |_| ImportError {
                details: plan
                    .source_detail(&path, "chord spelling requires more than two accidentals"),
                message: "chord spelling requires more than two accidentals".into(),
            };
            let root = spell(tonic, chord.root_step, chord.root).map_err(spelling_error)?;
            let bass = chord
                .slash_bass
                .then(|| spell(tonic, chord.bass_step, chord.bass))
                .transpose()
                .map_err(spelling_error)?;
            let tones = chord
                .tones()
                .map(|(degree, semitones)| spell(root, degree, semitones))
                .collect::<Result<Vec<_>, _>>()
                .map_err(spelling_error)?;
            events.push(HarmonyEvent {
                id: format!("score:harmony:{section_index}:{index}"),
                start_tick: TimelineTick(change.tick),
                end_tick: TimelineTick(
                    section
                        .chords
                        .get(index + 1)
                        .map_or(section.end_tick, |next| next.tick),
                ),
                chord: HarmonyChord::from_explicit(
                    tones,
                    Some(root),
                    bass,
                    Some(change.chord.clone()),
                )
                .map_err(|error| error.to_string())?,
            });
        }
    }
    Ok(events)
}

fn resolve_definition(
    spec: &Value,
    binding: Option<&PathBuf>,
    base: &Path,
    catalog: &BuiltInInstrumentCatalog,
) -> Result<PathBuf, String> {
    if let Some(definition) = spec["definition"].as_str() {
        return local_input_path(base, definition);
    }
    if spec["external"] == true {
        return binding
            .cloned()
            .ok_or_else(|| "external instrument requires a binding".into());
    }
    let preset = spec["preset"]
        .as_str()
        .ok_or("instrument requires a preset or definition")?;
    if preset
        .split('/')
        .any(|part| part.is_empty() || part == "." || part == ".." || part.contains(['\\', ':']))
    {
        return Err("unsafe preset reference".into());
    }
    let id = preset_id(preset);
    let builtin = catalog.resolve(&id)?;
    if preset.contains('/') && !builtin.base_dir.ends_with(Path::new(preset)) {
        return Err(format!(
            "preset '{preset}' does not match the bundled definition"
        ));
    }
    Ok(builtin.base_dir.join("definition.json"))
}

fn preset_id(preset: &str) -> String {
    preset
        .split_once('/')
        .and_then(|(category, name)| {
            name.split_once('-')
                .map(|(number, _)| format!("{category}-{number}"))
        })
        .unwrap_or_else(|| preset.to_owned())
}

fn package_matches(source: &Path, builtin: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(source) else {
        return false;
    };
    entries.into_iter().all(|entry| {
        let Ok(entry) = entry else {
            return false;
        };
        let Ok(kind) = entry.file_type() else {
            return false;
        };
        let target = builtin.join(entry.file_name());
        if kind.is_dir() {
            package_matches(&entry.path(), &target)
        } else if kind.is_file() {
            std::fs::read(entry.path())
                .ok()
                .zip(std::fs::read(target).ok())
                .is_some_and(|(a, b)| a == b)
        } else {
            false
        }
    })
}

pub(crate) fn inspect_definition(sonalloy: &Path, definition: &Path) -> Result<Value, String> {
    let mut command = std::process::Command::new(sonalloy);
    command
        .args(["instrument", "inspect"])
        .arg(definition)
        .arg("--json")
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let output = riffra_host::spawn_managed_sidecar(command)
        .and_then(|child| child.wait_with_output())
        .map_err(|error| format!("instrument inspection could not start: {error}"))?;
    if !output.status.success() {
        return Err(riffra_catalog::instrument::format_sonalloy_failure(
            "inspect", &output,
        ));
    }
    serde_json::from_slice(&output.stdout)
        .map_err(|error| format!("invalid instrument inspection: {error}"))
}

pub(super) fn validate_note(report: &Value, note: u8, velocity: u8) -> Result<(), String> {
    let triggered = report["layers"].as_array().is_some_and(|layers| {
        layers.iter().any(|layer| {
            let trigger = &layer["trigger"];
            trigger["key_min"]
                .as_u64()
                .is_some_and(|min| u64::from(note) >= min)
                && trigger["key_max"]
                    .as_u64()
                    .is_some_and(|max| u64::from(note) <= max)
                && trigger["velocity_min"]
                    .as_u64()
                    .is_some_and(|min| u64::from(velocity) >= min)
                && trigger["velocity_max"]
                    .as_u64()
                    .is_some_and(|max| u64::from(velocity) <= max)
        })
    });
    if triggered {
        Ok(())
    } else {
        Err(format!(
            "note {note} velocity {velocity} cannot trigger an instrument layer"
        ))
    }
}

fn parameter<'a>(report: &'a Value, id: &str) -> Result<&'a Value, String> {
    report["parameters"]
        .as_array()
        .and_then(|parameters| parameters.iter().find(|parameter| parameter["id"] == id))
        .ok_or_else(|| format!("unknown instrument parameter '{id}'"))
}

fn validate_parameter(report: &Value, id: &str, values: &[f32]) -> Result<(), String> {
    let descriptor = parameter(report, id)?;
    let min = descriptor["min"]
        .as_f64()
        .ok_or("parameter has no minimum")?;
    let max = descriptor["max"]
        .as_f64()
        .ok_or("parameter has no maximum")?;
    if values.iter().any(|value| {
        !value.is_finite()
            || (descriptor["scale"] != "linear_unbounded"
                && !(min..=max).contains(&f64::from(*value)))
    }) {
        return Err(format!("instrument parameter '{id}' is out of range"));
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn new_staged(root: &Path) -> StagedResources {
        static EMPTY_ROOT_DB: std::sync::OnceLock<LibraryDb> = std::sync::OnceLock::new();
        if root.as_os_str().is_empty() {
            let db = EMPTY_ROOT_DB.get_or_init(|| {
                let root = std::env::temp_dir()
                    .join(format!("riffra-score-staged-db-{}", uuid::Uuid::now_v7()));
                LibraryDb::open(&root).unwrap()
            });
            return StagedResources::new(db);
        }
        StagedResources::new(&LibraryDb::open(root).unwrap())
    }

    fn rebuild(
        previous: &CreativeSession,
        path: Option<&Path>,
        bindings: &BTreeMap<String, PathBuf>,
        data_root: &Path,
        catalog: &BuiltInInstrumentCatalog,
        scanner: &Path,
        sonalloy: &Path,
    ) -> Result<ScoreOutcome, ImportError> {
        let db = LibraryDb::open(data_root).unwrap();
        super::rebuild(previous, path, bindings, &db, catalog, scanner, sonalloy)
    }

    fn validate(
        path: &Path,
        bindings: &BTreeMap<String, PathBuf>,
        data_root: &Path,
        catalog: &BuiltInInstrumentCatalog,
        scanner: &Path,
        sonalloy: &Path,
    ) -> ScoreValidation {
        let db = LibraryDb::open(data_root).unwrap();
        super::validate(path, bindings, &db, catalog, scanner, sonalloy)
    }

    fn inspect(
        path: &Path,
        bindings: &BTreeMap<String, PathBuf>,
        events: bool,
        data_root: &Path,
        catalog: &BuiltInInstrumentCatalog,
        scanner: &Path,
        sonalloy: &Path,
    ) -> Result<ScoreInspection, ImportError> {
        let db = LibraryDb::open(data_root).unwrap();
        super::inspect(path, bindings, events, &db, catalog, scanner, sonalloy)
    }

    /// Builds a Session from a Score file for tests that do not probe plugins.
    pub(crate) fn session_from_score(
        yaml: &str,
        directory: &Path,
        data_root: &Path,
        catalog: &BuiltInInstrumentCatalog,
    ) -> CreativeSession {
        std::fs::create_dir_all(directory).unwrap();
        let path = directory.join("score.yaml");
        std::fs::write(&path, yaml).unwrap();
        let bindings = BTreeMap::new();
        let explicit = BTreeSet::new();
        let mut document = read_with_probe(
            ReadInput {
                path: &path,
                bindings: &bindings,
                explicit: &explicit,
                data_root,
                catalog,
                scanner: Path::new("unused"),
                sonalloy: Path::new("unused"),
                previous: None,
                unresolved: UnresolvedPlugins::Reject,
            },
            None,
            &|_, _, displays| {
                assert!(displays.is_empty());
                Ok(ParameterDescription {
                    parameters: Vec::new(),
                    parameter_values: Vec::new(),
                    state_data: None,
                    conversions: Vec::new(),
                })
            },
            &|definition| {
                std::fs::read_to_string(definition)
                    .map_err(|error| error.to_string())
                    .and_then(|text| serde_json::from_str(&text).map_err(|error| error.to_string()))
            },
        )
        .unwrap();
        let store = UserInstrumentStore::new(data_root, Path::new("unused"));
        let db = LibraryDb::open(data_root).unwrap();
        let mut staged = StagedResources::new(&db);
        let session = build(&mut document, None, &store, &mut staged, BuildMode::Stage).unwrap();
        staged.clear();
        session
    }

    const SCORE: &str = r#"{
        "meta":{"title":"Rebuild","bpm":120,"meter":"4/4","tuning":"12edo","gate":1},
        "form":[{"section":"verse","bars":1,"tonic":"C","scale":"ionian"}],
        "sections":{"verse":{"parts":{"main":{"instrument":"lead","phrase":"theme"}}}},
        "phrases":{"theme":["1 - - - | 3 - - - | 5 - - - | 1' - - -"]},
        "instruments":{"lead":{"preset":"TEST/001-lead"}}
    }"#;

    fn report() -> Value {
        serde_json::json!({
            "layers":[{"trigger":{"key_min":0,"key_max":127,"velocity_min":1,"velocity_max":127}}]
        })
    }

    fn document(yaml: &str) -> ScoreDocument {
        let plan = score::compile(yaml).expect("score compiles");
        let sources = plan
            .instruments
            .keys()
            .map(|id| {
                (
                    id.clone(),
                    Source {
                        definition: PathBuf::from(format!("/definitions/{id}.json")),
                        name: id.clone(),
                        report: report(),
                        built_in: Some(BuiltIn {
                            preset_id: format!("TEST-{id}"),
                            definition_json: "{}".into(),
                        }),
                    },
                )
            })
            .collect();
        ScoreDocument {
            path: PathBuf::from("/scores/score.yaml"),
            yaml: yaml.into(),
            plan,
            bindings: BTreeMap::new(),
            sources,
            production: BTreeMap::new(),
            automation: BTreeMap::new(),
            production_inputs: BTreeMap::new(),
            unresolved_automation: BTreeSet::new(),
            unresolved_diagnostics: Vec::new(),
            dependencies: Dependencies::new(),
        }
    }

    fn resolved_plugin(name: &str) -> plugin_source::ResolvedPlugin {
        use riffra_api::output::{PluginEntry, PluginFormat, PluginRole, PluginScanState};
        plugin_source::ResolvedPlugin {
            name: name.into(),
            entry: Some(PluginEntry {
                id: name.to_lowercase(),
                name: name.into(),
                vendor: None,
                version: None,
                identifier: Some(format!("{name}-class")),
                format: PluginFormat::Vst3,
                role: Some(PluginRole::Instrument),
                path: format!("/plugins/{name}.vst3"),
                bundle: true,
                modified_at_ms: None,
                scan_state: PluginScanState::Validated,
                realtime_warm_up_seconds: None,
                plays_own_score: false,
            }),
            plugin: Vst3Plugin::new(format!("/plugins/{name}.vst3")),
        }
    }

    fn insert_effects(
        production: &mut BTreeMap<String, ResolvedProduction>,
        field: &str,
        effects: &[score::production::EffectSpec],
    ) {
        for (index, effect) in effects.iter().enumerate() {
            let key = format!("{field}[{index}]");
            let bypassed = effect.bypassed.unwrap_or(false);
            match &effect.source {
                score::production::EffectSource::Vst3(vst3) => {
                    production.insert(
                        key,
                        ResolvedProduction::Vst3Effect {
                            plugin: resolved_plugin(&vst3.plugin),
                            bypassed,
                        },
                    );
                }
                score::production::EffectSource::Native(native) => {
                    production.insert(
                        key,
                        ResolvedProduction::NativeEffect {
                            effect_type: native.effect_type,
                            params: native.params.clone(),
                        },
                    );
                }
            }
        }
    }

    fn production_document(yaml: &str) -> ScoreDocument {
        let plan = score::compile(yaml).expect("production score compiles");
        let mut production = BTreeMap::new();
        for (id, source) in &plan.production_sources {
            let name = source.vst3.plugin.clone();
            production.insert(
                format!("instruments.{id}.source"),
                ResolvedProduction::Source {
                    plugin: resolved_plugin(&name),
                    velocity: source.velocity.clone(),
                },
            );
        }
        for (id, kit) in &plan.kits {
            let name = kit.source.vst3.plugin.clone();
            production.insert(
                format!("kits.{id}.source"),
                ResolvedProduction::Source {
                    plugin: resolved_plugin(&name),
                    velocity: kit.source.velocity.clone(),
                },
            );
            insert_effects(&mut production, &format!("kits.{id}.effects"), &kit.effects);
        }
        for (id, effects) in &plan.production_effects {
            insert_effects(
                &mut production,
                &format!("instruments.{id}.effects"),
                effects,
            );
        }
        if let Some(mix) = &plan.mix {
            for (id, bus) in &mix.buses {
                insert_effects(
                    &mut production,
                    &format!("mix.buses.{id}.effects"),
                    &bus.effects,
                );
            }
            insert_effects(&mut production, "mix.master.effects", &mix.master_effects);
        }
        ScoreDocument {
            path: PathBuf::from("/scores/production.yaml"),
            yaml: yaml.into(),
            plan,
            bindings: BTreeMap::new(),
            sources: BTreeMap::new(),
            production,
            automation: BTreeMap::new(),
            production_inputs: BTreeMap::new(),
            unresolved_automation: BTreeSet::new(),
            unresolved_diagnostics: Vec::new(),
            dependencies: Dependencies::new(),
        }
    }

    fn store(root: &Path) -> UserInstrumentStore {
        UserInstrumentStore::new(root, Path::new("sonalloy"))
    }

    #[test]
    fn audio_input_connects_the_sender_track_independently_of_name_order() {
        let root =
            std::env::temp_dir().join(format!("riffra-score-input-{}", uuid::Uuid::now_v7()));
        let store = store(&root);
        let mut staged = new_staged(&root);
        for (sender, receiver) in [("a", "z"), ("z", "a")] {
            let mut score: Value = serde_json::from_str(SCORE).unwrap();
            score["instruments"] = json!({
                sender: {"preset": "TEST/001-lead"},
                receiver: {"preset": "TEST/002-input", "audio_input": sender}
            });
            score["sections"]["verse"]["parts"] = json!({
                "first": {"instrument": sender, "phrase": "theme"},
                "second": {"instrument": sender, "phrase": "theme"},
                "receiver": {"instrument": receiver, "phrase": "theme"}
            });
            let mut document = document(&score.to_string());
            document.sources.get_mut(receiver).unwrap().report["external_audio"] =
                json!({"required_input_channels": 2});

            let session = build(&mut document, None, &store, &mut staged, BuildMode::Stage)
                .expect("external input build");

            let tracks = &session.arrangement.tracks;
            let source_ids = tracks
                .iter()
                .filter(|track| track.score_instrument.as_deref() == Some(sender))
                .map(|track| track.id.clone())
                .collect::<Vec<_>>();
            // Both sender parts merge into the sender's single lane.
            assert_eq!(source_ids.len(), 1);
            let receiver_track = tracks
                .iter()
                .find(|track| track.score_instrument.as_deref() == Some(receiver))
                .unwrap();
            assert_eq!(receiver_track.external_audio_source_track_ids, source_ids);
        }
    }

    #[test]
    fn validation_and_inspection_resolve_vst_without_sonalloy_or_persistent_assets() {
        use riffra_api::output::{
            PluginEntry, PluginFormat, PluginRole, PluginScanState, ScanReport,
        };
        let root =
            std::env::temp_dir().join(format!("riffra-score-production-{}", uuid::Uuid::now_v7()));
        let score_dir = root.join("music/song");
        let library_dir = root.join("library/instruments");
        let vst_path = root.join("Synth.vst3");
        std::fs::create_dir_all(&score_dir).unwrap();
        std::fs::create_dir_all(&vst_path).unwrap();
        let report = ScanReport {
            root: root.to_string_lossy().into_owned(),
            started_at_ms: 0,
            finished_at_ms: 0,
            issues: Vec::new(),
            plugins: vec![PluginEntry {
                id: "synth".into(),
                name: "Synth".into(),
                vendor: None,
                version: None,
                identifier: Some("class-id".into()),
                format: PluginFormat::Vst3,
                role: Some(PluginRole::Instrument),
                path: vst_path.to_string_lossy().into_owned(),
                bundle: true,
                modified_at_ms: None,
                scan_state: PluginScanState::Validated,
                realtime_warm_up_seconds: None,
                plays_own_score: false,
            }],
        };
        riffra_catalog::plugins::catalog::save(&root, &report).unwrap();
        let mut score: Value = serde_json::from_str(SCORE).unwrap();
        score["instruments"]["lead"] =
            json!({"external":true, "source":{"vst3":{"plugin":"Synth"}}});
        let score_path = score_dir.join("score.yaml");
        std::fs::write(&score_path, score.to_string()).unwrap();
        let catalog = crate::test_support::empty_built_in_catalog();
        let validation = validate(
            &score_path,
            &BTreeMap::new(),
            &root,
            catalog,
            Path::new("unused-scanner"),
            Path::new("unavailable-sonalloy"),
        );
        assert!(validation.valid, "{:?}", validation.diagnostics);
        std::fs::create_dir_all(&library_dir).unwrap();
        std::fs::write(
            library_dir.join("lead.yaml"),
            "source: {vst3: {plugin: Wrong}}\n",
        )
        .unwrap();
        let preset = root.join("presets/FAKE/001-decoy");
        std::fs::create_dir_all(&preset).unwrap();
        std::fs::write(preset.join("definition.json"), "{}").unwrap();
        assert!(
            resolve_definition(
                &json!({"preset":"FAKE/001-decoy"}),
                None,
                &score_dir,
                catalog
            )
            .is_err()
        );
        let inspection = inspect(
            &score_path,
            &BTreeMap::new(),
            false,
            &root,
            catalog,
            Path::new("unused-scanner"),
            Path::new("unavailable-sonalloy"),
        )
        .unwrap();
        assert!(matches!(
            inspection.instruments[0].kind,
            ScoreInstrumentKind::Vst3
        ));
        assert_eq!(inspection.instruments[0].definition, None);
        assert_eq!(
            inspection.instruments[0].plugin_identifier.as_deref(),
            Some("class-id")
        );
        assert_eq!(inspection.tracks.len(), 1);
        assert_eq!(inspection.tracks[0].id, "lead");
        assert_eq!(inspection.tracks[0].kind, "instrument");
        assert_eq!(inspection.tracks[0].note_count, 4);
        assert_eq!(
            inspection.tracks[0].plugin_identifier.as_deref(),
            Some("class-id")
        );
        assert!(!root.join("assets").exists());
        assert!(!root.join("instruments").exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn native_sidechain_targets_accept_only_the_compressor() {
        // Arrange
        use riffra_api::output::{
            PluginEntry, PluginFormat, PluginRole, PluginScanState, ScanReport,
        };
        let root = std::env::temp_dir().join(format!(
            "riffra-score-sidechain-{}",
            riffra_core::new_instance_id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let plugins = ["Synth", "Bass"]
            .into_iter()
            .map(|name| {
                let path = root.join(format!("{name}.vst3"));
                std::fs::create_dir_all(&path).unwrap();
                PluginEntry {
                    id: name.into(),
                    name: name.into(),
                    vendor: None,
                    version: None,
                    identifier: Some(format!("{name}-class")),
                    format: PluginFormat::Vst3,
                    role: Some(PluginRole::Instrument),
                    path: path.to_string_lossy().into_owned(),
                    bundle: true,
                    modified_at_ms: None,
                    scan_state: PluginScanState::Validated,
                    realtime_warm_up_seconds: None,
                    plays_own_score: false,
                }
            })
            .collect();
        riffra_catalog::plugins::catalog::save(
            &root,
            &ScanReport {
                root: root.to_string_lossy().into_owned(),
                started_at_ms: 0,
                finished_at_ms: 0,
                plugins,
                issues: Vec::new(),
            },
        )
        .unwrap();
        let score = |effect: &str| {
            format!(
                r#"{{
                "meta":{{"title":"Sidechain","bpm":120,"meter":"4/4","tuning":"12edo"}},
                "form":[{{"section":"verse","bars":1,"tonic":"C","scale":"ionian"}}],
                "sections":{{"verse":{{"parts":{{"main":{{"instrument":"bass","phrase":"theme"}}}}}}}},
                "phrases":{{"theme":["1:16"]}},
                "instruments":{{
                    "drums":{{"source":{{"vst3":{{"plugin":"Synth"}}}}}},
                    "bass":{{
                        "source":{{"vst3":{{"plugin":"Bass"}}}},
                        "effects":[{{"id":"comp","native":{{{effect}}}}}]
                    }}
                }},
                "mix":{{"sidechain":[{{"from":"drums","to":{{"instrument":"bass","effect":"comp"}}}}]}}
            }}"#
            )
        };
        let catalog = crate::test_support::empty_built_in_catalog();

        // Act
        let session = session_from_score(
            &score(r#""type":"compressor""#),
            &root.join("source"),
            &root,
            catalog,
        );

        // Assert: the compressor declares the sidechain input itself
        let effect = &session
            .arrangement
            .tracks
            .iter()
            .find(|track| track.score_instrument.as_deref() == Some("bass"))
            .expect("the bass track is built")
            .effects[0];
        assert!(effect.as_internal().is_some());
        assert!(
            session
                .arrangement
                .mixer
                .sidechain_sends
                .iter()
                .any(|send| send.target_device_id == effect.id)
        );

        // Act / Assert: the other native effects reject the route during resolution
        for (effect_type, declaration) in [
            ("eq", r#""type":"eq""#),
            ("utility", r#""type":"utility""#),
            (
                "compressor-character",
                r#""type":"compressor","mode":"character""#,
            ),
        ] {
            let path = root.join(format!("{effect_type}.yaml"));
            std::fs::write(&path, score(declaration)).unwrap();
            let validation = validate(
                &path,
                &BTreeMap::new(),
                &root,
                catalog,
                Path::new("unused-scanner"),
                Path::new("unavailable-sonalloy"),
            );
            assert!(!validation.valid, "{effect_type} accepted a sidechain");
            assert!(
                validation.diagnostics[0]
                    .message
                    .contains("does not accept a sidechain input"),
                "{:?}",
                validation.diagnostics
            );
        }

        // Act / Assert: native automation rejects non-automatable, non-step discrete,
        // and out-of-range physical values.
        let invalid_automation_cases = [
            (
                "non_automatable",
                "eq",
                "hpf_enabled",
                "step",
                "true",
                "not automatable",
            ),
            (
                "discrete_linear",
                "eq",
                "band1_enabled",
                "linear",
                "true",
                "step",
            ),
            (
                "out_of_range",
                "compressor",
                "threshold_db",
                "linear",
                "12.0",
                "-60..=0",
            ),
        ];
        for (label, effect_type, parameter, interpolation, value, expected) in
            invalid_automation_cases
        {
            let yaml = format!(
                r#"{{
                "meta":{{"title":"Auto","bpm":120,"meter":"4/4","tuning":"12edo"}},
                "form":[{{"section":"verse","bars":1,"tonic":"C","scale":"ionian"}}],
                "sections":{{"verse":{{"parts":{{"main":{{"instrument":"bass","phrase":"theme"}}}}}}}},
                "phrases":{{"theme":["1:16"]}},
                "instruments":{{
                    "bass":{{
                        "source":{{"vst3":{{"plugin":"Bass"}}}},
                        "effects":[{{"id":"fx","native":{{"type":"{effect_type}"}}}}]
                    }}
                }},
                "mix":{{"automation":[{{
                    "target":{{"effect":{{"instrument":"bass","id":"fx"}},"parameter":"{parameter}"}},
                    "section":"verse",
                    "interpolation":"{interpolation}",
                    "points":[{{"at":{{"bar":1,"step":1}},"value":{value}}}]
                }}]}}
            }}"#
            );
            let path = root.join(format!("auto-{label}.yaml"));
            std::fs::write(&path, yaml).unwrap();
            let validation = validate(
                &path,
                &BTreeMap::new(),
                &root,
                catalog,
                Path::new("unused-scanner"),
                Path::new("unavailable-sonalloy"),
            );
            assert!(!validation.valid, "{label} should fail validation");
            assert!(
                validation
                    .diagnostics
                    .iter()
                    .any(|diag| diag.message.to_lowercase().contains(expected)),
                "{label}: {:?}",
                validation.diagnostics
            );
        }

        // Act / Assert: VST3 device parameter automation still rejects values above 1.0 at resolution.
        let vst3_out_of_range = r#"{
            "meta":{"title":"Vst3Auto","bpm":120,"meter":"4/4","tuning":"12edo"},
            "form":[{"section":"verse","bars":1,"tonic":"C","scale":"ionian"}],
            "sections":{"verse":{"parts":{"main":{"instrument":"bass","phrase":"theme"}}}},
            "phrases":{"theme":["1:16"]},
            "instruments":{"bass":{"source":{"vst3":{"plugin":"Bass"}}}},
            "mix":{"automation":[{
                "target":{"source":"bass","parameter":"Cutoff"},
                "section":"verse",
                "interpolation":"linear",
                "points":[{"at":{"bar":1,"step":1},"value":1.5}]
            }]}
        }"#;
        let vst3_path = root.join("auto-vst3-range.yaml");
        std::fs::write(&vst3_path, vst3_out_of_range).unwrap();
        let Err(vst3_err) = read_with_probe(
            ReadInput {
                path: &vst3_path,
                bindings: &BTreeMap::new(),
                explicit: &std::collections::BTreeSet::new(),
                data_root: &root,
                catalog,
                scanner: Path::new("unused-scanner"),
                sonalloy: Path::new("unavailable-sonalloy"),
                previous: None,
                unresolved: UnresolvedPlugins::Reject,
            },
            Some(vst3_out_of_range),
            &|_, _, _| {
                Ok(serde_json::from_value(json!({
                    "parameters": [{
                        "parameterId": "cutoff",
                        "index": 0,
                        "name": "Cutoff",
                        "defaultValue": 0.5,
                        "automatable": true,
                        "discrete": false,
                        "choices": []
                    }],
                    "parameterValues": [0.5],
                    "stateData": null,
                    "conversions": []
                }))
                .unwrap())
            },
            &|_| Ok(json!({})),
        ) else {
            panic!("VST3 value > 1.0 must fail validation");
        };
        assert!(
            vst3_err.message.contains("expected normalized value 0..1"),
            "{:?}",
            vst3_err
        );
        assert_eq!(
            vst3_err.details.get("path").and_then(Value::as_str),
            Some("mix.automation[0].points[0]")
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn recommended_ranges_warn_once_per_built_in_instrument_and_skip_kit_members() {
        let root = std::env::temp_dir().join(format!(
            "riffra-score-range-{}",
            riffra_core::new_instance_id()
        ));
        std::fs::create_dir_all(root.join("resources")).unwrap();
        std::fs::write(root.join("definition.json"), "{}").unwrap();
        std::fs::write(
            root.join("manifest.json"),
            serde_json::json!({
                "sourceRelease": "vtest",
                "presets": [{
                    "id": "BASS-001",
                    "name": "Bass",
                    "author": "Riffra",
                    "category": "Bass",
                    "tags": ["test"],
                    "recommendedRange": {"minMidi": 60, "maxMidi": 72},
                    "preview": {
                        "tempoBpm": 120.0,
                        "ticksPerBeat": 480,
                        "timeSignature": {"numerator": 4, "denominator": 4},
                        "lengthTicks": 1920,
                        "notes": [{"tick": 0, "durationTicks": 480, "note": 60, "velocity": 100}]
                    },
                    "definitionPath": "definition.json",
                    "resourceBasePath": "resources"
                }]
            })
            .to_string(),
        )
        .unwrap();
        let catalog = BuiltInInstrumentCatalog::load(&root).unwrap();
        let plan = score::compile(
            r#"{
                "meta":{"title":"Range","bpm":120,"meter":"4/4","tuning":"12edo","reference_octave":4,"gate":1},
                "form":[{"section":"phrase","bars":2,"tonic":"C","scale":"ionian"}],
                "sections":{"phrase":{
                    "parts":{
                        "bass":{"instrument":"bass","phrase":["1,:1 .:15","1'':1 .:15"]},
                        "vst":{"instrument":"vst","phrase":[".:8 1,:1 .:7",".:16"]}
                    },
                    "events":[{"kind":"hit","instrument":"kick","at":{"bar":1,"step":1}}]
                }},
                "instruments":{
                    "bass":{"preset":"BASS/001-test"},
                    "vst":{"preset":"BASS/001-test","source":{"vst3":{"plugin":"Synth"}}},
                    "kick":{"kit":"drums","trigger_note_midi":30}
                },
                "kits":{"drums":{"source":{"vst3":{"plugin":"Drums"}}}}
            }"#,
        )
        .unwrap();

        let warnings = recommended_range_warnings(&plan, &catalog);

        assert_eq!(warnings.len(), 1);
        assert_eq!(warnings[0].path, "instruments.bass.preset");
        assert!(warnings[0].message.contains("2 notes outside"));
        assert!(warnings[0].message.contains("60..=72"));
        assert!(warnings[0].message.contains("lowest 48"));
        assert!(warnings[0].message.contains("highest 84"));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn design_stage_instruments_validate_with_warnings_and_a_default_trigger_note() {
        let root = std::env::temp_dir().join(format!(
            "riffra-score-design-{}",
            riffra_core::new_instance_id()
        ));
        let score_dir = root.join("music/song");
        std::fs::create_dir_all(&score_dir).unwrap();
        let score = json!({
            "meta":{"title":"Sketch","bpm":120,"meter":"4/4","tuning":"12edo","reference_octave":4,"gate":1},
            "form":[{"section":"verse","bars":1,"tonic":"C","scale":"ionian"}],
            "sections":{"verse":{"drums":"beat"}},
            "drums":{"beat":{"kick":"x...|....|....|...."}},
            "instruments":{
                "lead":{"role":"lead","sound":"warm lead"},
                "kick":{"role":"drums","sound":"tight kick"}
            }
        });
        let path = score_dir.join("score.yaml");
        std::fs::write(&path, score.to_string()).unwrap();
        let catalog = crate::test_support::empty_built_in_catalog();

        let validation = validate(
            &path,
            &BTreeMap::new(),
            &root,
            catalog,
            Path::new("unused-scanner"),
            Path::new("unavailable-sonalloy"),
        );

        assert!(validation.valid, "{:?}", validation.diagnostics);
        assert_eq!(
            validation
                .diagnostics
                .iter()
                .map(|diagnostic| (diagnostic.severity, diagnostic.path.as_str()))
                .collect::<Vec<_>>(),
            [
                (ScoreDiagnosticSeverity::Warning, "instruments.lead"),
                (ScoreDiagnosticSeverity::Warning, "instruments.kick"),
                (
                    ScoreDiagnosticSeverity::Warning,
                    "instruments.kick.trigger_note_midi"
                ),
            ]
        );
        let inspection = inspect(
            &path,
            &BTreeMap::new(),
            true,
            &root,
            catalog,
            Path::new("unused-scanner"),
            Path::new("unavailable-sonalloy"),
        )
        .expect("design stage score inspects");
        let kick = inspection
            .lanes
            .iter()
            .find(|lane| lane.id == "kick")
            .expect("kick lane");
        assert_eq!(kick.events.len(), 1);
        assert_eq!(kick.events[0]["event"]["type"], "note");
        assert_eq!(kick.events[0]["event"]["note"], 60);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn staging_a_design_stage_score_requires_a_source_and_an_explicit_trigger_note() {
        let root = std::env::temp_dir().join(format!(
            "riffra-score-design-stage-{}",
            riffra_core::new_instance_id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let store = store(&root);
        let mut staged = new_staged(&root);
        let score = json!({
            "meta":{"title":"Sketch","bpm":120,"meter":"4/4","tuning":"12edo","reference_octave":4,"gate":1},
            "form":[{"section":"verse","bars":1,"tonic":"C","scale":"ionian"}],
            "sections":{"verse":{"drums":"beat"}},
            "drums":{"beat":{"kick":"x...|....|....|...."}},
            "instruments":{
                "lead":{"role":"lead","sound":"warm lead"},
                "kick":{"role":"drums","sound":"tight kick"}
            }
        });

        let mut source_less = document(&score.to_string());
        source_less.sources.clear();
        let error = build(
            &mut source_less,
            None,
            &store,
            &mut staged,
            BuildMode::Stage,
        )
        .expect_err("missing sound source");
        assert_eq!(error.details["path"], "instruments.lead");
        assert_eq!(
            error.message,
            "expected exactly one of preset, definition, or external: true"
        );

        let mut with_sources = document(&score.to_string());
        let error = build(
            &mut with_sources,
            None,
            &store,
            &mut staged,
            BuildMode::Stage,
        )
        .expect_err("missing trigger note");
        assert!(error.message.contains("instruments.kick.trigger_note_midi"));
        assert!(error.message.contains("score quarter 0"));
        drop(staged);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn production_diagnostics_identify_plugin_state_and_patch_fields() {
        use riffra_api::output::{
            PluginEntry, PluginFormat, PluginRole, PluginScanState, ScanReport,
        };
        let root =
            std::env::temp_dir().join(format!("riffra-score-diagnostics-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(&root).unwrap();
        let entries = [
            ("Bass", PluginRole::Instrument),
            ("Drums", PluginRole::Instrument),
            ("Compressor", PluginRole::Effect),
            ("EQ", PluginRole::Effect),
            ("Reverb", PluginRole::Effect),
        ];
        let plugins = entries
            .into_iter()
            .map(|(name, role)| {
                let path = root.join(format!("{name}.vst3"));
                std::fs::create_dir_all(&path).unwrap();
                PluginEntry {
                    id: name.into(),
                    name: name.into(),
                    vendor: None,
                    version: None,
                    identifier: Some(format!("{name}-class")),
                    format: PluginFormat::Vst3,
                    role: Some(role),
                    path: path.to_string_lossy().into_owned(),
                    bundle: true,
                    modified_at_ms: None,
                    scan_state: PluginScanState::Validated,
                    realtime_warm_up_seconds: None,
                    plays_own_score: false,
                }
            })
            .collect();
        riffra_catalog::plugins::catalog::save(
            &root,
            &ScanReport {
                root: root.to_string_lossy().into_owned(),
                started_at_ms: 0,
                finished_at_ms: 0,
                plugins,
                issues: vec![],
            },
        )
        .unwrap();
        let path = root.join("score.yaml");
        for (owner, expected) in [
            ("plugin", "instruments.bass.source.vst3.plugin"),
            ("source", "instruments.bass.source.vst3.state"),
            ("invalid", "instruments.bass.source.vst3.state"),
            ("mismatch", "instruments.bass.source.vst3.state"),
            ("kit", "kits.drums.source.vst3.state"),
            ("effect", "instruments.bass.effects[0].vst3.state"),
            ("patch", "instruments.bass.source.vst3.patch"),
        ] {
            let mut score: Value = serde_json::from_str(PRODUCTION).unwrap();
            match owner {
                "plugin" => {
                    score["instruments"]["bass"]["source"]["vst3"]["plugin"] = json!("Missing")
                }
                "source" => {
                    score["instruments"]["bass"]["source"]["vst3"]["state"] = json!("missing.json")
                }
                "invalid" | "mismatch" => {
                    let contents = if owner == "invalid" {
                        "{".to_owned()
                    } else {
                        json!({"schemaVersion":2,"pluginIdentifier":"other-class","pluginPath":"old", "parameterValues":[], "stateData":null}).to_string()
                    };
                    std::fs::write(root.join("invalid.json"), contents).unwrap();
                    score["instruments"]["bass"]["source"]["vst3"]["state"] = json!("invalid.json");
                }
                "kit" => score["kits"]["drums"]["source"]["vst3"]["state"] = json!("missing.json"),
                "effect" => {
                    score["instruments"]["bass"]["effects"][0]["vst3"]["state"] =
                        json!("missing.json")
                }
                "patch" => {
                    std::fs::write(root.join("state.json"), json!({"schemaVersion":2,"pluginIdentifier":"Bass-class","pluginPath":"old", "parameterValues":[], "stateData":null}).to_string()).unwrap();
                    let vst3 = &mut score["instruments"]["bass"]["source"]["vst3"];
                    vst3["state"] = json!("state.json");
                    vst3["patch"] = json!([{"op":"set", "path":"Plugin/Mode", "value":"Warm"}]);
                }
                _ => unreachable!(),
            }
            std::fs::write(&path, score.to_string()).unwrap();
            let result = validate(
                &path,
                &BTreeMap::new(),
                &root,
                crate::test_support::empty_built_in_catalog(),
                Path::new("unused-scanner"),
                Path::new("unavailable-sonalloy"),
            );
            assert!(!result.valid, "{owner}");
            assert_eq!(result.diagnostics[0].path, expected, "{owner}");
            assert!(
                result.diagnostics[0].line > 0 && result.diagnostics[0].column > 0,
                "{owner}"
            );
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn plugins_missing_from_the_catalog_are_warnings_only_when_inspecting() {
        // Arrange
        let root =
            std::env::temp_dir().join(format!("riffra-score-unresolved-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(&root).unwrap();
        let mut score: Value = serde_json::from_str(&with_automation(PRODUCTION)).unwrap();
        score["instruments"]["bass"]["source"]["vst3"] = json!({
            "plugin":"Bass", "identifier":"bass-class", "state":"missing.json", "params":{"Cutoff":0.5}
        });
        // The Master names the same plugin as the Kit, so each use is reported.
        score["mix"]["master"]["effects"][0]["vst3"]["plugin"] = json!("EQ");
        let lanes = score["mix"]["automation"].as_array_mut().unwrap();
        let mix_lanes = lanes.len();
        for target in [
            json!({"source":"bass", "parameter":"Cutoff"}),
            json!({"effect":{"instrument":"bass", "id":"duck"}, "parameter":"Mix"}),
        ] {
            lanes.push(json!({
                "target":target, "section":"verse",
                "points":[{"at":{"bar":1,"step":1}, "value":0.2}]
            }));
        }
        let path = root.join("score.yaml");
        std::fs::write(&path, score.to_string()).unwrap();
        let catalog = crate::test_support::empty_built_in_catalog();
        let scanner = Path::new("unavailable-scanner");
        let sonalloy = Path::new("unavailable-sonalloy");
        let bindings = BTreeMap::new();

        // Act
        let inspection =
            inspect(&path, &bindings, true, &root, catalog, scanner, sonalloy).unwrap();
        let validation = validate(&path, &bindings, &root, catalog, scanner, sonalloy);
        let imported = import(
            &ProjectImportScoreParams {
                path: path.clone(),
                bindings: bindings.clone(),
            },
            &LibraryDb::open(&root).unwrap(),
            catalog,
            scanner,
            sonalloy,
        );

        // Assert
        assert_eq!(
            inspection
                .diagnostics
                .iter()
                .map(|issue| issue.path.as_str())
                .collect::<Vec<_>>(),
            [
                "instruments.bass.source.vst3.plugin",
                "kits.drums.source.vst3.plugin",
                "instruments.bass.effects[0].vst3.plugin",
                "kits.drums.effects[0].vst3.plugin",
                "mix.buses.room.effects[0].vst3.plugin",
                "mix.master.effects[0].vst3.plugin",
                "mix.automation[5]",
                "mix.automation[6]",
            ]
        );
        assert!(inspection.diagnostics.iter().all(|issue| {
            issue.severity == ScoreDiagnosticSeverity::Warning
                && issue.line > 0
                && !issue.message.contains("candidates")
        }));
        let bass = inspection
            .instruments
            .iter()
            .find(|instrument| instrument.id == "bass")
            .unwrap();
        assert_eq!(bass.plugin_name.as_deref(), Some("Bass"));
        assert_eq!(bass.plugin_identifier.as_deref(), Some("bass-class"));
        assert_eq!(bass.plugin_path, None);
        let bass_track = inspection
            .tracks
            .iter()
            .find(|track| track.id == "bass")
            .unwrap();
        assert_eq!(bass_track.note_count, 4);
        assert_eq!(bass_track.plugin_identifier.as_deref(), Some("bass-class"));
        assert_eq!(inspection.kits[0].plugin_name, "Drums");
        assert_eq!(
            inspection
                .effects
                .iter()
                .map(|effect| (effect.plugin_name.as_str(), effect.plugin_path.as_deref()))
                .collect::<Vec<_>>(),
            [
                ("Compressor", None),
                ("EQ", None),
                ("Reverb", None),
                ("EQ", None)
            ]
        );
        assert_eq!(inspection.sidechains.len(), 1);
        assert_eq!(inspection.automation.len(), mix_lanes);

        let expected = "instruments.bass.source.vst3.plugin";
        assert!(!validation.valid);
        assert_eq!(validation.diagnostics[0].path, expected);
        assert_eq!(imported.err().unwrap().details["path"], expected);
        std::fs::remove_dir_all(root).unwrap();
    }

    fn notes(session: &CreativeSession) -> Vec<(u64, u8)> {
        session.arrangement.midi_clips[0]
            .notes
            .iter()
            .map(|note| (note.start_tick.0, note.note))
            .collect()
    }

    const SPELLING: &str = r#"{
        "meta":{"title":"Spelling","bpm":120,"meter":"4/4","tuning":"12edo","gate":1},
        "form":[
            {"section":"flat","bars":1,"tonic":"Eb"},
            {"section":"slash","bars":1,"tonic":"F"}
        ],
        "sections":{"flat":{"chords":["b6:maj7"]},"slash":{"chords":["4:maj7/5"]}},
        "instruments":{"lead":{"external":true}}
    }"#;

    const UNSPELLABLE: &str = r##"{
        "meta":{"title":"Unspellable","bpm":120,"meter":"4/4","tuning":"12edo","gate":1},
        "form":[{"section":"flat","bars":1,"tonic":"G#"}],
        "sections":{"flat":{"chords":["#4:aug"]}},
        "instruments":{"lead":{"external":true}}
    }"##;

    #[test]
    fn harmony_spells_roots_and_tones_from_the_section_tonic() {
        // Arrange
        let plan = crate::score::compile(SPELLING).expect("the Score compiles");

        // Act
        let events = harmony_events(&plan).expect("harmony is spelled");

        // Assert
        assert_eq!(
            events
                .iter()
                .map(|event| (
                    event.chord.name.as_str(),
                    event.chord.root.map(|root| root.to_string()),
                    event.chord.bass.map(|bass| bass.to_string()),
                    event
                        .chord
                        .tones
                        .iter()
                        .map(ToString::to_string)
                        .collect::<Vec<_>>(),
                ))
                .collect::<Vec<_>>(),
            [
                (
                    "b6:maj7",
                    Some("Cb".into()),
                    None,
                    vec!["Cb".into(), "Eb".into(), "Gb".into(), "Bb".into()],
                ),
                (
                    "4:maj7/5",
                    Some("Bb".into()),
                    Some("C".into()),
                    vec!["Bb".into(), "D".into(), "F".into(), "A".into()],
                ),
            ]
        );
    }

    #[test]
    fn a_chord_that_needs_more_than_two_accidentals_is_rejected() {
        // Arrange
        let plan = crate::score::compile(UNSPELLABLE).expect("the Score compiles");

        // Act
        let error = harmony_events(&plan).expect_err("the chord cannot be spelled");

        // Assert
        assert_eq!(
            error.message,
            "chord spelling requires more than two accidentals"
        );
        assert_eq!(error.details["path"], "sections.flat.chords");
    }

    const PRODUCTION: &str = r#"{
        "meta":{"title":"Production","bpm":120,"meter":"4/4","tuning":"12edo","gate":1},
        "form":[{"section":"verse","bars":1,"tonic":"C","scale":"ionian"}],
        "instruments":{
            "bass":{"source":{"vst3":{"plugin":"Bass"},"velocity":[[1,64],[127,64]]},"effects":[{"id":"duck","vst3":{"plugin":"Compressor"}}]},
            "kick":{"kit":"drums","trigger_note_midi":36},
            "snare":{"kit":"drums","trigger_note_midi":38},
            "ambience":{"audio":true,"gain_db":-5}
        },
        "kits":{"drums":{"source":{"vst3":{"plugin":"Drums"},"velocity":[[1,40],[127,40]]},"effects":[{"id":"kit-eq","vst3":{"plugin":"EQ"}}]}},
        "drums":{"beat":{"kick":"x...|....|....|....","snare":"....|x...|....|...."}},
        "sections":{"verse":{"drums":"beat","parts":{"main":{"instrument":"bass","phrase":"theme"}}}},
        "phrases":{"theme":["1 - - - | 3 - - - | 5 - - - | 1' - - -"]},
        "mix":{
            "tracks":{
                "bass":{"output":"rhythm","sends":{"room":-18}},
                "drums":{"gain_db":-2,"pan":0.0,"output":"rhythm","sends":{"room":{"level_db":-14,"position":"pre","enabled":true}}}
            },
            "buses":{
                "rhythm":{"kind":"group","gain_db":-2,"pan":0},
                "room":{"kind":"return","effects":[{"id":"reverb","vst3":{"plugin":"Reverb"}}]}
            },
            "sidechain":[{"from":"drums","to":{"instrument":"bass","effect":"duck"},"level_db":0,"position":"post"}],
            "master":{"gain_db":-1,"effects":[{"id":"limiter","vst3":{"plugin":"Limiter"}}]}
        }
    }"#;

    #[test]
    fn velocity_maps_interpolate_and_keep_the_endpoints() {
        let map = [(1, 18), (64, 68), (127, 120)];

        assert_eq!(mapped_velocity(None, 100), 100);
        assert_eq!(mapped_velocity(Some(&map), 1), 18);
        assert_eq!(mapped_velocity(Some(&map), 32), 43);
        assert_eq!(mapped_velocity(Some(&map), 64), 68);
        assert_eq!(mapped_velocity(Some(&map), 96), 94);
        assert_eq!(mapped_velocity(Some(&map), 127), 120);
    }

    #[test]
    fn a_control_starting_at_a_ramp_end_is_sent_after_it() {
        let root = std::env::temp_dir().join(format!(
            "riffra-score-adjacent-controls-{}",
            riffra_core::new_instance_id()
        ));
        let store = store(&root);
        let score = r#"{
            "meta":{"title":"Adjacent","bpm":120,"meter":"4/4","tuning":"12edo","gate":1},
            "form":[{"section":"verse","bars":1,"tonic":"C"}],
            "instruments":{"bass":{"source":{"vst3":{"plugin":"Bass"}}}},
            "sections":{"verse":{"events":[
                {"kind":"automation","instrument":"bass","control":"cc:1","from_value":0,"to_value":127,"at":{"bar":1,"step":1},"duration_quarters":1},
                {"kind":"automation","instrument":"bass","control":"mod_wheel","from_value":0.25,"to_value":1,"at":{"bar":1,"step":5},"duration_quarters":1},
                {"kind":"cc","instrument":"bass","number":1,"value":32,"at":{"bar":1,"step":9}},
                {"kind":"automation","instrument":"bass","control":"cc:64","from_value":127,"to_value":0,"at":{"bar":1,"step":1},"duration_quarters":1},
                {"kind":"sustain","instrument":"bass","down":true,"at":{"bar":1,"step":5}}
            ]}}
        }"#;
        let mut document = production_document(score);
        let mut staged = new_staged(&root);
        let session = build(&mut document, None, &store, &mut staged, BuildMode::Stage)
            .expect("production build");

        let mut events = session.arrangement.midi_clips[0]
            .instrument_control_events
            .clone();
        events.sort_by_key(|event| (event.tick, event.source_order));
        let ppq = u64::from(document.plan.ticks_per_beat);
        let kinds_at = |tick: u64| {
            events
                .iter()
                .filter(|event| event.tick.0 == tick)
                .map(|event| event.kind.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            kinds_at(ppq),
            [
                InstrumentControlEventKind::ControlChange {
                    number: 1,
                    value: 127
                },
                InstrumentControlEventKind::ControlChange {
                    number: 64,
                    value: 0
                },
                InstrumentControlEventKind::ModWheel { value: 0.25 },
                InstrumentControlEventKind::SustainPedal { down: true },
            ]
        );
        assert_eq!(
            kinds_at(2 * ppq),
            [
                InstrumentControlEventKind::ModWheel { value: 1.0 },
                InstrumentControlEventKind::ControlChange {
                    number: 1,
                    value: 32
                },
            ]
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn production_build_attaches_performance_controls_to_vst3_and_kit() {
        let root = std::env::temp_dir().join(format!(
            "riffra-score-performance-controls-{}",
            riffra_core::new_instance_id()
        ));
        let store = store(&root);
        let score = r#"{
            "meta":{"title":"Controls","bpm":120,"meter":"4/4","tuning":"12edo","gate":1},
            "form":[{"section":"verse","bars":1,"tonic":"C","scale":"ionian"}],
            "instruments":{
                "bass":{"source":{
                    "vst3":{"plugin":"Bass"},
                    "articulations":{
                        "default":{"keyswitch":24,"mode":"latch"},
                        "mute":{"keyswitch":26,"mode":"latch"},
                        "open":{"keyswitch":27,"mode":"hold"},
                        "expression":{"cc":{"number":11,"value":96,"reset":64}}
                    }
                }},
                "kick":{"kit":"drums","trigger_note_midi":36}
            },
            "kits":{"drums":{
                "source":{
                    "vst3":{"plugin":"Drums"},
                    "articulations":{
                        "default":{"keyswitch":24,"mode":"latch"},
                        "mute":{"keyswitch":26,"mode":"latch"}
                    }
                }
            }},
            "sections":{"verse":{
                "parts":{"main":{"instrument":"bass","phrase":"theme"}},
                "events":[
                    {"kind":"sustain","instrument":"bass","down":true,"at":{"bar":1,"step":2}},
                    {"kind":"pitch_bend","instrument":"bass","value":-0.25,"at":{"bar":1,"step":3}},
                    {"kind":"mod_wheel","instrument":"bass","value":0.5,"at":{"bar":1,"step":4}},
                    {"kind":"aftertouch","instrument":"bass","value":0.75,"at":{"bar":1,"step":5}},
                    {"kind":"mod_wheel","instrument":"drums","value":0.5,"at":{"bar":1,"step":6}},
                    {"kind":"articulation","instrument":"bass","name":"open","at":{"bar":1,"offset_quarters":1},"duration_quarters":1},
                    {"kind":"articulation","instrument":"bass","name":"mute","at":{"bar":1,"step":1},"duration_quarters":"63/64"},
                    {"kind":"articulation","instrument":"bass","name":"expression","at":{"bar":1,"step":9},"duration_quarters":1},
                    {"kind":"articulation","instrument":"bass","name":"open","at":{"bar":1,"step":13},"duration_quarters":1},
                    {"kind":"cc","instrument":"bass","number":1,"value":100,"at":{"bar":1,"step":15}},
                    {"kind":"articulation","instrument":"drums","name":"mute","at":{"bar":1,"step":1},"duration_quarters":2},
                    {"kind":"cc","instrument":"drums","number":74,"value":96,"at":{"bar":1,"step":9}},
                    {"kind":"hit","instrument":"kick","at":{"bar":1,"step":1}}
                ]
            }},
            "phrases":{"theme":["1 - - - | 3 - - - | 5 - - - | 1' - - -"]}
        }"#;
        let mut document = production_document(score);
        let mut staged = new_staged(&root);
        let session = build(&mut document, None, &store, &mut staged, BuildMode::Stage)
            .expect("production build");

        let bass_tracks = session
            .arrangement
            .tracks
            .iter()
            .filter(|track| track.score_instrument.as_deref() == Some("bass"))
            .collect::<Vec<_>>();
        assert_eq!(bass_tracks.len(), 1);
        for track in &bass_tracks {
            let clip = session
                .arrangement
                .midi_clips
                .iter()
                .find(|clip| clip.track_id == track.id)
                .expect("bass clip");
            assert!(clip.instrument_control_events.iter().any(|event| matches!(
                event.kind,
                InstrumentControlEventKind::KeySwitch {
                    note: 26,
                    mode: KeySwitchMode::Latch,
                    down: true
                }
            )));
            assert!(clip.instrument_control_events.iter().any(|event| matches!(
                event.kind,
                InstrumentControlEventKind::KeySwitch {
                    note: 27,
                    mode: KeySwitchMode::Hold,
                    down: true
                }
            )));
            assert!(clip.instrument_control_events.iter().any(|event| matches!(
                event.kind,
                InstrumentControlEventKind::ControlChange {
                    number: 11,
                    value: 96
                }
            )));
            assert!(clip.instrument_control_events.iter().any(|event| matches!(
                event.kind,
                InstrumentControlEventKind::ControlChange {
                    number: 1,
                    value: 100
                }
            )));
            // Unified performance controls reach VST3 tracks too.
            assert!(clip.instrument_control_events.iter().any(|event| matches!(
                event.kind,
                InstrumentControlEventKind::SustainPedal { down: true }
            )));
            assert!(clip.instrument_control_events.iter().any(|event| matches!(
                event.kind,
                InstrumentControlEventKind::PitchBend { value } if (value + 0.25).abs() < 1e-6
            )));
            assert!(clip.instrument_control_events.iter().any(|event| matches!(
                event.kind,
                InstrumentControlEventKind::ModWheel { value } if (value - 0.5).abs() < 1e-6
            )));
            assert!(clip.instrument_control_events.iter().any(|event| matches!(
                event.kind,
                InstrumentControlEventKind::Aftertouch { value } if (value - 0.75).abs() < 1e-6
            )));
            let default_index = clip
                .instrument_control_events
                .iter()
                .position(|event| {
                    matches!(
                        event.kind,
                        InstrumentControlEventKind::KeySwitch {
                            note: 24,
                            down: true,
                            ..
                        }
                    )
                })
                .expect("default key switch");
            let open_index = clip
                .instrument_control_events
                .iter()
                .position(|event| {
                    matches!(
                        event.kind,
                        InstrumentControlEventKind::KeySwitch {
                            note: 27,
                            down: true,
                            ..
                        }
                    )
                })
                .expect("open key switch");
            assert!(default_index < open_index);
            assert!(
                clip.instrument_control_events[default_index].source_order
                    < clip.instrument_control_events[open_index].source_order
            );
        }
        let kit = session
            .arrangement
            .tracks
            .iter()
            .find(|track| track.score_instrument.as_deref() == Some("kit:drums"))
            .expect("kit track");
        let kit_clip = session
            .arrangement
            .midi_clips
            .iter()
            .find(|clip| clip.track_id == kit.id)
            .expect("kit clip");
        assert!(
            kit_clip
                .instrument_control_events
                .iter()
                .any(|event| matches!(
                    event.kind,
                    InstrumentControlEventKind::KeySwitch {
                        note: 26,
                        mode: KeySwitchMode::Latch,
                        down: true
                    }
                ))
        );
        assert!(
            kit_clip
                .instrument_control_events
                .iter()
                .any(|event| matches!(
                    event.kind,
                    InstrumentControlEventKind::ControlChange {
                        number: 74,
                        value: 96
                    }
                ))
        );
        // Unified controls targeted at the kit id ride the kit clip.
        assert!(
            kit_clip
                .instrument_control_events
                .iter()
                .any(|event| matches!(
                    event.kind,
                    InstrumentControlEventKind::ModWheel { value } if (value - 0.5).abs() < 1e-6
                ))
        );
        assert_eq!(session.arrangement.tracks.len(), 2);

        let device_ids = session
            .arrangement
            .tracks
            .iter()
            .map(|track| {
                track
                    .instrument
                    .as_ref()
                    .map(|instrument| instrument.id.clone())
            })
            .collect::<Vec<_>>();
        let mut again = production_document(score);
        let rebuilt = build(
            &mut again,
            Some(&session),
            &store,
            &mut staged,
            BuildMode::Stage,
        )
        .expect("performance control rebuild");
        assert_eq!(
            rebuilt
                .arrangement
                .tracks
                .iter()
                .map(|track| track
                    .instrument
                    .as_ref()
                    .map(|instrument| instrument.id.clone()))
                .collect::<Vec<_>>(),
            device_ids
        );
        assert!(session.score_owned_difference(&rebuilt).is_none());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn built_in_control_events_survive_performance_control_import() {
        let mut score: Value = serde_json::from_str(SCORE).unwrap();
        score["sections"]["verse"]["events"] = serde_json::json!([
            {"kind":"mod_wheel","instrument":"lead","value":0.5,"at":{"bar":1,"step":1}},
            {"kind":"sustain","instrument":"lead","down":true,"at":{"bar":1,"step":2}},
            {"kind":"pitch_bend","instrument":"lead","value":-0.25,"at":{"bar":1,"step":3}}
        ]);
        let root = std::env::temp_dir().join(format!(
            "riffra-score-controls-{}",
            riffra_core::new_instance_id()
        ));
        let store = store(&root);
        let mut document = document(&score.to_string());
        let mut staged = new_staged(&root);
        let session = build(&mut document, None, &store, &mut staged, BuildMode::Stage)
            .expect("built-in build");
        let clip = &session.arrangement.midi_clips[0];
        assert!(
            clip.instrument_control_events
                .iter()
                .any(|event| matches!(event.kind, InstrumentControlEventKind::ModWheel { .. }))
        );
        assert!(clip.instrument_control_events.iter().any(|event| matches!(
            event.kind,
            InstrumentControlEventKind::SustainPedal { down: true }
        )));
        assert!(
            clip.instrument_control_events
                .iter()
                .any(|event| matches!(event.kind, InstrumentControlEventKind::PitchBend { .. }))
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn production_build_aggregates_kits_applies_velocity_and_builds_the_mixer() {
        let root = std::env::temp_dir().join(format!(
            "riffra-score-production-build-{}",
            riffra_core::new_instance_id()
        ));
        let store = store(&root);
        let mut document = production_document(PRODUCTION);
        let mut staged = new_staged(&root);
        let session = build(&mut document, None, &store, &mut staged, BuildMode::Stage)
            .expect("production build");

        assert_eq!(session.arrangement.tracks.len(), 3);
        let bass = &session.arrangement.tracks[0];
        assert_eq!(bass.score_instrument.as_deref(), Some("bass"));
        assert_eq!(bass.id.as_str(), "score:track:bass");
        let bass_device = bass.instrument.as_ref().expect("bass device");
        assert!(matches!(bass_device.source, TrackInstrumentSource::Vst3(_)));
        assert_eq!(bass_device.id.as_str(), "score:device:bass:source");
        assert_eq!(
            bass.effects[0].id.as_str(),
            "score:device:instrument:bass:effect:duck"
        );
        assert_eq!(session.arrangement.midi_clips[0].notes.len(), 4);
        assert!(
            session.arrangement.midi_clips[0]
                .notes
                .iter()
                .all(|note| note.velocity == 64)
        );

        let drums = &session.arrangement.tracks[1];
        assert_eq!(drums.score_instrument.as_deref(), Some("kit:drums"));
        assert_eq!(drums.id.as_str(), "score:track:drums");
        assert_eq!(
            drums.instrument.as_ref().expect("kit device").id.as_str(),
            "score:device:drums:source"
        );
        assert_eq!(drums.gain_db, -2.0);
        assert_eq!(
            drums.effects[0].id.as_str(),
            "score:device:kit:drums:effect:kit-eq"
        );
        let kit_clip = &session.arrangement.midi_clips[1];
        assert_eq!(kit_clip.notes.len(), 2);
        assert!(kit_clip.notes.iter().all(|note| note.velocity == 40));
        assert_eq!(
            kit_clip
                .notes
                .iter()
                .map(|note| note.note)
                .collect::<Vec<_>>(),
            [36, 38]
        );

        let ambience = &session.arrangement.tracks[2];
        assert_eq!(ambience.kind, TrackKind::Audio);
        assert_eq!(ambience.score_instrument.as_deref(), Some("ambience"));
        assert_eq!(ambience.id.as_str(), "score:track:ambience");
        assert_eq!(ambience.gain_db, -5.0);

        let mixer = &session.arrangement.mixer;
        assert_eq!(mixer.buses.len(), 2);
        assert_eq!(mixer.sends.len(), 2);
        assert_eq!(mixer.sidechain_sends.len(), 1);
        assert_eq!(mixer.master_effects.len(), 1);
        assert_eq!(session.settings.master_db, -1.0);
        assert_eq!(
            bass.output_bus_id.as_deref(),
            Some("score:bus:group:rhythm")
        );
        assert_eq!(
            mixer.sidechain_sends[0].target_device_id.as_str(),
            "score:device:instrument:bass:effect:duck"
        );
        assert!(staged.snapshots.is_empty() && staged.assets.is_empty());

        let mut again = production_document(PRODUCTION);
        let rebuilt = build(
            &mut again,
            Some(&session),
            &store,
            &mut staged,
            BuildMode::Stage,
        )
        .expect("no-op production rebuild");
        assert!(session.score_owned_difference(&rebuilt).is_none());
        let _ = std::fs::remove_dir_all(root);
    }

    const KIT_SEND: &str = r#"{
        "meta":{"title":"Kit Send","bpm":120,"meter":"4/4","tuning":"12edo","gate":1},
        "form":[{"section":"verse","bars":1,"tonic":"C","scale":"ionian"}],
        "instruments":{
            "kit:lead":{"source":{"vst3":{"plugin":"Lead"}}},
            "kick":{"kit":"drums","trigger_note_midi":36}
        },
        "kits":{"drums":{"source":{"vst3":{"plugin":"Drums"}}}},
        "drums":{"beat":{"kick":"x...|....|....|...."}},
        "sections":{"verse":{"drums":"beat","parts":{"lead":{"instrument":"kit:lead","phrase":"theme"}}}},
        "phrases":{"theme":["1 - - - | 3 - - - | 5 - - - | 1' - - -"]},
        "mix":{
            "tracks":{
                "kit:lead":{"output":"rhythm","sends":{"room":-12}},
                "drums":{"gain_db":-2,"output":"rhythm","sends":{"room":-14}}
            },
            "buses":{"rhythm":{"kind":"group"},"room":{"kind":"return"}},
            "automation":[
                {"target":{"send":{"kit":"drums","bus":"room"}},"section":"verse","points":[{"at":{"bar":1,"step":1},"value":-20}]},
                {"target":{"send":{"instrument":"kit:lead","bus":"room"}},"section":"verse","points":[{"at":{"bar":1,"step":1},"value":-18}]}
            ]
        }
    }"#;

    #[test]
    fn kit_and_instrument_ids_keep_their_own_mix_and_send_automation() {
        let root = std::env::temp_dir().join(format!(
            "riffra-score-kit-send-{}",
            riffra_core::new_instance_id()
        ));
        let store = store(&root);
        let mut document = production_document(KIT_SEND);
        let mut staged = new_staged(&root);
        let session = build(&mut document, None, &store, &mut staged, BuildMode::Stage)
            .expect("kit send build");

        let lead = session
            .arrangement
            .tracks
            .iter()
            .find(|track| track.score_instrument.as_deref() == Some("kit:lead"))
            .expect("lead track");
        let drums = session
            .arrangement
            .tracks
            .iter()
            .find(|track| track.score_instrument.as_deref() == Some("kit:drums"))
            .expect("drums track");
        assert_eq!(
            score_track_identity(&document.plan, lead),
            Some(("kit:lead".into(), "instrument"))
        );
        assert_eq!(
            score_track_identity(&document.plan, drums),
            Some(("drums".into(), "kit"))
        );
        assert_eq!(
            lead.output_bus_id.as_deref(),
            Some("score:bus:group:rhythm")
        );
        assert_eq!(
            drums.output_bus_id.as_deref(),
            Some("score:bus:group:rhythm")
        );
        assert_eq!(lead.gain_db, 0.0);
        assert_eq!(drums.gain_db, -2.0);

        let send = |track_id: &TrackId, level_db: f64| {
            session
                .arrangement
                .mixer
                .sends
                .iter()
                .find(|send| {
                    send.track_id == *track_id
                        && send.return_bus_id == "score:bus:return:room"
                        && send.level_db == level_db
                })
                .unwrap_or_else(|| panic!("missing send for {track_id} at {level_db}"))
                .id
                .clone()
        };
        let lead_send = send(&lead.id, -12.0);
        let drums_send = send(&drums.id, -14.0);
        for (send_id, value) in [(&drums_send, -20.0), (&lead_send, -18.0)] {
            assert!(session.arrangement.automation_lanes.iter().any(|lane| {
                lane.target
                    == AutomationTarget::SendLevel {
                        send_id: (*send_id).clone(),
                    }
                    && lane.points[0].value == value
            }));
        }

        let track_ids = session
            .arrangement
            .tracks
            .iter()
            .map(|track| track.id.clone())
            .collect::<Vec<_>>();
        let mut again = production_document(KIT_SEND);
        let rebuilt = build(
            &mut again,
            Some(&session),
            &store,
            &mut staged,
            BuildMode::Stage,
        )
        .expect("kit send rebuild");
        assert_eq!(
            rebuilt
                .arrangement
                .tracks
                .iter()
                .map(|track| track.id.clone())
                .collect::<Vec<_>>(),
            track_ids
        );
        assert_eq!(
            rebuilt
                .arrangement
                .automation_lanes
                .iter()
                .map(|lane| lane.id.clone())
                .collect::<Vec<_>>(),
            session
                .arrangement
                .automation_lanes
                .iter()
                .map(|lane| lane.id.clone())
                .collect::<Vec<_>>()
        );
        let _ = std::fs::remove_dir_all(root);
    }

    /// The Kit Send Score with one automation target replaced.
    fn kit_send_target(target: &str) -> String {
        const KIT_TARGET: &str = r#"{"send":{"kit":"drums","bus":"room"}}"#;
        assert!(
            KIT_SEND.contains(KIT_TARGET),
            "the fixture carries a kit send target"
        );
        KIT_SEND.replace(KIT_TARGET, &format!(r#"{{"send":{target}}}"#))
    }

    #[test]
    fn kit_and_instrument_send_targets_describe_the_same_lane() {
        // Arrange
        let kit = score::compile(&kit_send_target(r#"{"kit":"drums","bus":"room"}"#))
            .expect("kit send compiles");
        let instrument = score::compile(&kit_send_target(r#"{"instrument":"drums","bus":"room"}"#))
            .expect("instrument send compiles");

        // Act
        let kit_target = &kit.mix.as_ref().unwrap().automation[0].target;
        let instrument_target = &instrument.mix.as_ref().unwrap().automation[0].target;

        // Assert
        assert_eq!(kit_target, instrument_target);
    }

    #[test]
    fn send_targets_reject_an_ambiguous_or_missing_owner() {
        for (target, message) in [
            (
                r#"{"instrument":"drums","kit":"drums","bus":"room"}"#,
                "write exactly one of instrument or kit",
            ),
            (
                r#"{"bus":"room"}"#,
                "write exactly one of instrument or kit",
            ),
        ] {
            let error = score::compile(&kit_send_target(target)).unwrap_err();
            assert_eq!(error.path, "mix.automation[0].target.send");
            assert_eq!(error.message, message);
        }
    }

    #[test]
    fn production_rebuild_keeps_semantic_ids_and_updates_only_the_change() {
        let root = std::env::temp_dir().join(format!(
            "riffra-score-production-rebuild-{}",
            riffra_core::new_instance_id()
        ));
        let store = store(&root);
        let mut first = production_document(PRODUCTION);
        let mut staged = new_staged(&root);
        let session = build(&mut first, None, &store, &mut staged, BuildMode::Stage)
            .expect("initial production build");
        let track_ids = session
            .arrangement
            .tracks
            .iter()
            .map(|track| track.id.clone())
            .collect::<Vec<_>>();
        let device_ids = session
            .arrangement
            .tracks
            .iter()
            .filter_map(|track| track.instrument.as_ref())
            .map(|instrument| instrument.id.clone())
            .collect::<Vec<_>>();
        let clip_ids = session
            .arrangement
            .midi_clips
            .iter()
            .map(|clip| clip.id.clone())
            .collect::<Vec<_>>();
        let effect_ids = session
            .arrangement
            .tracks
            .iter()
            .flat_map(|track| &track.effects)
            .map(|effect| effect.id.clone())
            .collect::<Vec<_>>();
        let bus_ids = session
            .arrangement
            .mixer
            .buses
            .iter()
            .map(|bus| bus.id.clone())
            .collect::<Vec<_>>();
        let send_ids = session
            .arrangement
            .mixer
            .sends
            .iter()
            .map(|send| send.id.clone())
            .collect::<Vec<_>>();
        let sidechain_ids = session
            .arrangement
            .mixer
            .sidechain_sends
            .iter()
            .map(|send| send.id.clone())
            .collect::<Vec<_>>();

        let changed = PRODUCTION
            .replace("3 - - -", "4 - - -")
            .replace(r#""drums":{"gain_db":-2"#, r#""drums":{"gain_db":-4"#)
            .replace(r#""master":{"gain_db":-1"#, r#""master":{"gain_db":-3"#);
        let mut second = production_document(&changed);
        let rebuilt = build(
            &mut second,
            Some(&session),
            &store,
            &mut staged,
            BuildMode::Stage,
        )
        .expect("production rebuild");

        assert_eq!(
            rebuilt
                .arrangement
                .tracks
                .iter()
                .map(|track| track.id.clone())
                .collect::<Vec<_>>(),
            track_ids
        );
        assert_eq!(
            rebuilt
                .arrangement
                .tracks
                .iter()
                .filter_map(|track| track.instrument.as_ref())
                .map(|instrument| instrument.id.clone())
                .collect::<Vec<_>>(),
            device_ids
        );
        assert_eq!(
            rebuilt
                .arrangement
                .midi_clips
                .iter()
                .map(|clip| clip.id.clone())
                .collect::<Vec<_>>(),
            clip_ids
        );
        assert_eq!(
            rebuilt
                .arrangement
                .tracks
                .iter()
                .flat_map(|track| &track.effects)
                .map(|effect| effect.id.clone())
                .collect::<Vec<_>>(),
            effect_ids
        );
        assert_eq!(
            rebuilt
                .arrangement
                .mixer
                .buses
                .iter()
                .map(|bus| bus.id.clone())
                .collect::<Vec<_>>(),
            bus_ids
        );
        assert_eq!(
            rebuilt
                .arrangement
                .mixer
                .sends
                .iter()
                .map(|send| send.id.clone())
                .collect::<Vec<_>>(),
            send_ids
        );
        assert_eq!(
            rebuilt
                .arrangement
                .mixer
                .sidechain_sends
                .iter()
                .map(|send| send.id.clone())
                .collect::<Vec<_>>(),
            sidechain_ids
        );
        assert_eq!(rebuilt.arrangement.midi_clips[0].notes[1].note, 65);
        assert_eq!(rebuilt.arrangement.tracks[1].gain_db, -4.0);
        assert_eq!(rebuilt.settings.master_db, -3.0);
        assert!(rebuilt.score_owned_difference(&rebuilt).is_none());
        assert!(session.score_owned_difference(&rebuilt).is_some());
        let _ = std::fs::remove_dir_all(root);
    }

    fn one_sample_wav() -> Vec<u8> {
        let mut wav = Vec::from(&b"RIFF"[..]);
        wav.extend_from_slice(&40_u32.to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16_u32.to_le_bytes());
        wav.extend_from_slice(&1_u16.to_le_bytes());
        wav.extend_from_slice(&1_u16.to_le_bytes());
        wav.extend_from_slice(&44_100_u32.to_le_bytes());
        wav.extend_from_slice(&88_200_u32.to_le_bytes());
        wav.extend_from_slice(&2_u16.to_le_bytes());
        wav.extend_from_slice(&16_u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&2_u32.to_le_bytes());
        wav.extend_from_slice(&[0, 0]);
        wav
    }

    fn with_audio_clip(score: &str) -> String {
        score
            .replace(
                r#""ambience":{"audio":true,"gain_db":-5}"#,
                r#""ambience":{"audio":true,"gain_db":-5},"ambience2":{"audio":true,"gain_db":-8}"#,
            )
            .replace(
                r#""sections":{"verse":{"drums":"beat","parts":{"main":{"instrument":"bass","phrase":"theme"}}}}"#,
                r#""sections":{"verse":{"drums":"beat","parts":{"main":{"instrument":"bass","phrase":"theme"}},"audio_clips":[{"id":"rain","instrument":"ambience","file":"audio/rain.wav","at":{"bar":1,"step":1}},{"id":"thunder","instrument":"ambience2","file":"audio/thunder.wav","at":{"bar":1,"step":1}}]}}"#,
            )
    }

    const INPUT_REUSE: &str = r#"{
        "meta":{"title":"Input Reuse","bpm":120,"meter":"4/4","tuning":"12edo","gate":1},
        "form":[{"section":"verse","bars":1,"tonic":"C","scale":"ionian"},{"section":"verse","bars":1,"tonic":"C","scale":"ionian"},{"section":"bridge","bars":1,"tonic":"C","scale":"ionian"}],
        "instruments":{
            "bass":{"source":{"vst3":{"plugin":"Bass","params":{"Cutoff":0.5}}}}
        },
        "sections":{"verse":{"parts":{"main":{"instrument":"bass","phrase":"theme"}}},"bridge":{"parts":{"main":{"instrument":"bass","phrase":"theme"}}}},
        "phrases":{"theme":["1 - - - | 3 - - - | 5 - - - | 1' - - -"]},
        "mix":{"automation":[{"target":{"source":"bass","parameter":"Cutoff"},"section":"verse","points":[{"at":{"bar":1,"step":9},"value":0.2},{"at":{"bar":1,"step":1},"value":0.8}]},{"target":{"source":"bass","parameter":"Cutoff"},"section":"bridge","points":[{"at":{"bar":1,"step":5},"value":0.4}]}]}
    }"#;

    #[test]
    fn rebuild_restores_score_plugin_state_after_manual_edits() {
        use riffra_api::output::{
            PluginEntry, PluginFormat, PluginRole, PluginScanState, ScanReport,
        };

        let root = std::env::temp_dir().join(format!(
            "riffra-score-manual-edit-{}",
            riffra_core::new_instance_id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let score_path = root.join("score.yaml");
        let yaml = r#"{
            "meta":{"title":"State","bpm":120,"meter":"4/4","tuning":"12edo","gate":1},
            "form":[{"section":"verse","bars":1,"tonic":"C","scale":"ionian"}],
            "instruments":{"bass":{"source":{"vst3":{"plugin":"Bass","params":{"Cutoff":0.5}}},"effects":[{"id":"filter","vst3":{"plugin":"Filter","state":"filter-state.json","params":{"Cutoff":0.5}}}]}},
            "sections":{"verse":{"parts":{"main":{"instrument":"bass","phrase":"theme"}}}},
            "phrases":{"theme":["1 - - - | 3 - - - | 5 - - - | 1' - - -"]}
        }"#;
        std::fs::write(&score_path, yaml).unwrap();
        std::fs::write(
            root.join("filter-state.json"),
            serde_json::to_vec(&json!({
                "schemaVersion": 2,
                "pluginIdentifier": "Filter-class",
                "pluginPath": root.join("Filter.vst3").to_string_lossy(),
                "parameterValues": [0.1],
                "stateData": "c2NvcmU="
            }))
            .unwrap(),
        )
        .unwrap();
        let entries = [
            ("Bass", PluginRole::Instrument),
            ("Filter", PluginRole::Effect),
        ]
        .into_iter()
        .map(|(name, role)| {
            let path = root.join(format!("{name}.vst3"));
            std::fs::create_dir_all(&path).unwrap();
            PluginEntry {
                id: name.into(),
                name: name.into(),
                vendor: None,
                version: None,
                identifier: Some(format!("{name}-class")),
                format: PluginFormat::Vst3,
                role: Some(role),
                path: path.to_string_lossy().into_owned(),
                bundle: true,
                modified_at_ms: None,
                scan_state: PluginScanState::Validated,
                realtime_warm_up_seconds: None,
                plays_own_score: false,
            }
        })
        .collect();
        riffra_catalog::plugins::catalog::save(
            &root,
            &ScanReport {
                root: root.to_string_lossy().into_owned(),
                started_at_ms: 0,
                finished_at_ms: 0,
                plugins: entries,
                issues: Vec::new(),
            },
        )
        .unwrap();
        let probes = std::cell::Cell::new(0);
        let describe = |_: &Path, _: &Vst3Plugin, displays: &[DisplayRequest]| {
            probes.set(probes.get() + 1);
            assert!(displays.is_empty());
            Ok(ParameterDescription {
                parameters: vec![riffra_catalog::plugins::validation::ParameterInfo {
                    index: 0,
                    parameter_id: Some("cutoff".into()),
                    name: "Cutoff".into(),
                    default_value: 0.0,
                    automatable: false,
                    discrete: false,
                    choices: Vec::new(),
                }],
                parameter_values: vec![0.0],
                state_data: None,
                conversions: Vec::new(),
            })
        };
        let bindings = BTreeMap::new();
        let explicit = BTreeSet::new();
        let catalog = crate::test_support::empty_built_in_catalog();
        let store = store(&root);
        let mut staged = new_staged(&root);
        let mut document = read_with_probe(
            ReadInput {
                path: &score_path,
                bindings: &bindings,
                explicit: &explicit,
                data_root: &root,
                catalog,
                scanner: Path::new("unused"),
                sonalloy: Path::new("unused"),
                previous: None,
                unresolved: UnresolvedPlugins::Reject,
            },
            None,
            &describe,
            &|definition| {
                std::fs::read_to_string(definition)
                    .map_err(|error| error.to_string())
                    .and_then(|text| serde_json::from_str(&text).map_err(|error| error.to_string()))
            },
        )
        .unwrap();
        let session = build(&mut document, None, &store, &mut staged, BuildMode::Stage).unwrap();
        assert_eq!(probes.get(), 2);

        let unchanged = rebuild(
            &session,
            None,
            &bindings,
            &root,
            catalog,
            Path::new("unavailable-scanner"),
            Path::new("unused"),
        )
        .unwrap();
        assert!(unchanged.candidate(&session).is_none());
        assert_eq!(probes.get(), 2);
        let mut edited = session.clone();
        edited.arrangement.tracks[0]
            .instrument
            .as_mut()
            .unwrap()
            .as_vst3_mut()
            .unwrap()
            .parameter_values[0] = 0.9;
        edited.arrangement.tracks[0].effects[0]
            .as_vst3_mut()
            .unwrap()
            .state_data = Some("bWFudWFs".into());

        let outcome = rebuild_with_probe(
            RebuildInput {
                previous: &edited,
                path: None,
                bindings: &bindings,
                text: None,
                db: &LibraryDb::open(&root).unwrap(),
                catalog,
                scanner: Path::new("unused"),
                sonalloy: Path::new("unused"),
                allow_unlinked: false,
            },
            &describe,
        )
        .unwrap();
        assert!(outcome.changed);
        assert!(!outcome.yaml_changed);
        let restored = outcome
            .candidate(&edited)
            .expect("manual edits must be replaced");
        assert_eq!(probes.get(), 4);
        let track = &restored.arrangement.tracks[0];
        assert_eq!(
            track
                .instrument
                .as_ref()
                .unwrap()
                .as_vst3()
                .unwrap()
                .parameter_values,
            [0.5]
        );
        assert_eq!(track.effects[0].as_vst3().unwrap().parameter_values, [0.5]);
        assert_eq!(
            track.effects[0].as_vst3().unwrap().state_data.as_deref(),
            Some("c2NvcmU=")
        );
        let unchanged = rebuild(
            &restored,
            None,
            &bindings,
            &root,
            catalog,
            Path::new("unavailable-scanner"),
            Path::new("unused"),
        )
        .unwrap();
        assert!(unchanged.candidate(&restored).is_none());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn unchanged_plugin_inputs_reuse_the_canonical_state_without_a_probe() {
        use riffra_api::output::{
            PluginEntry, PluginFormat, PluginRole, PluginScanState, ScanReport,
        };

        let root = std::env::temp_dir().join(format!(
            "riffra-score-input-reuse-{}",
            riffra_core::new_instance_id()
        ));
        let score_dir = root.join("music/song");
        std::fs::create_dir_all(&score_dir).unwrap();
        let plugin_path = root.join("Bass.vst3");
        std::fs::create_dir_all(&plugin_path).unwrap();
        riffra_catalog::plugins::catalog::save(
            &root,
            &ScanReport {
                root: root.to_string_lossy().into_owned(),
                started_at_ms: 0,
                finished_at_ms: 0,
                issues: Vec::new(),
                plugins: vec![PluginEntry {
                    id: "bass".into(),
                    name: "Bass".into(),
                    vendor: None,
                    version: None,
                    identifier: Some("bass-class".into()),
                    format: PluginFormat::Vst3,
                    role: Some(PluginRole::Instrument),
                    path: plugin_path.to_string_lossy().into_owned(),
                    bundle: true,
                    modified_at_ms: None,
                    scan_state: PluginScanState::Validated,
                    realtime_warm_up_seconds: None,
                    plays_own_score: false,
                }],
            },
        )
        .unwrap();
        let score_path = score_dir.join("score.yaml");
        std::fs::write(&score_path, INPUT_REUSE).unwrap();

        let plan = score::compile(INPUT_REUSE).unwrap();
        let spec = &plan.production_sources["bass"].vst3;
        let mut plugin = Vst3Plugin::new(plugin_path.to_string_lossy().into_owned());
        let lane = &plan.mix.as_ref().unwrap().automation[0];
        let pending = PendingAutomation {
            use_key: "instruments.bass.source".into(),
            parameter: "Cutoff".into(),
            interpolation: lane.interpolation,
            points: lane
                .points
                .iter()
                .map(|point| point.value.clone())
                .collect(),
            requests: vec![None; lane.points.len()],
        };
        let entry = riffra_catalog::plugins::catalog::selected_named_plugin(
            &root,
            "Bass",
            None,
            PluginRole::Instrument,
        )
        .unwrap();
        let second_lane = &plan.mix.as_ref().unwrap().automation[1];
        let second = PendingAutomation {
            use_key: pending.use_key.clone(),
            parameter: pending.parameter.clone(),
            interpolation: second_lane.interpolation,
            points: second_lane
                .points
                .iter()
                .map(|point| point.value.clone())
                .collect(),
            requests: vec![None; second_lane.points.len()],
        };
        let input_fingerprint =
            production_input_fingerprint(spec, &plugin, &entry, &[&pending, &second]);
        plugin.parameter_values = vec![0.5];
        let fingerprint = ScoreProductionInput {
            fingerprint: input_fingerprint,
            state_fingerprint: plugin_state_fingerprint(&plugin),
            automation: vec![
                ScoreAutomationResolution {
                    parameter_id: "cutoff-id".into(),
                    values: vec![0.2, 0.8],
                },
                ScoreAutomationResolution {
                    parameter_id: "cutoff-id".into(),
                    values: vec![0.4],
                },
            ],
        };
        let mut previous = CreativeSession::new(1);
        let mut track = Track::instrument("score:track:1".try_into().unwrap(), "bass".into());
        let mut instrument = TrackInstrument::vst3(
            "score:device:1".try_into().unwrap(),
            "Bass".into(),
            plugin_path.to_string_lossy().into_owned(),
        )
        .unwrap();
        *instrument.as_vst3_mut().unwrap() = plugin;
        track.instrument = Some(instrument);
        track.score_instrument = Some("bass".into());
        previous.arrangement.tracks.push(track);
        previous.arrangement.automation_lanes.push(AutomationLane {
            id: "score:automation:test".try_into().unwrap(),
            target: AutomationTarget::DeviceParameter {
                device_id: "score:device:1".try_into().unwrap(),
                parameter_id: "cutoff-id".into(),
            },
            interpolation: AutomationInterpolation::Linear,
            points: vec![AutomationPoint {
                id: "point:test".into(),
                tick: TimelineTick(0),
                value: 0.2,
            }],
        });
        previous.score_source = Some(ScoreSource {
            file_name: "score.yaml".into(),
            yaml: INPUT_REUSE.into(),
            path: Some(score_path.to_string_lossy().into_owned()),
            bindings: BTreeMap::new(),
            production_inputs: BTreeMap::from([(
                "instruments.bass.source".into(),
                fingerprint.clone(),
            )]),
        });

        let bindings = BTreeMap::new();
        let explicit = BTreeSet::new();
        let catalog = crate::test_support::empty_built_in_catalog();
        let mut document = read(ReadInput {
            path: &score_path,
            bindings: &bindings,
            explicit: &explicit,
            data_root: &root,
            catalog,
            scanner: Path::new("unavailable-scanner"),
            sonalloy: Path::new("unavailable-sonalloy"),
            previous: Some(&previous),
            unresolved: UnresolvedPlugins::Reject,
        })
        .expect("unchanged inputs reuse the previous plugin without probing");
        assert_eq!(
            document.production_inputs.get("instruments.bass.source"),
            Some(&fingerprint)
        );
        assert_eq!(
            document.production["instruments.bass.source"]
                .plugin()
                .expect("the source is a VST3 plugin")
                .plugin
                .path,
            plugin_path.to_string_lossy()
        );
        assert_eq!(document.automation[&0].parameter_id, "cutoff-id");
        assert_eq!(document.automation[&0].values, [0.2, 0.8]);
        assert_eq!(document.automation[&1].values, [0.4]);

        let store = store(&root);
        let mut staged = new_staged(&root);
        let mut session = build(
            &mut document,
            Some(&previous),
            &store,
            &mut staged,
            BuildMode::Stage,
        )
        .unwrap();
        let baseline = session.clone();
        let bass = &baseline.arrangement.tracks[0];
        assert_eq!(
            bass.instrument
                .as_ref()
                .unwrap()
                .as_vst3()
                .unwrap()
                .parameter_values,
            [0.5]
        );
        let lane = &session.arrangement.automation_lanes[0];
        assert_eq!(
            lane.points
                .iter()
                .map(|point| point.value)
                .collect::<Vec<_>>(),
            [0.8, 0.2, 0.8, 0.2, 0.4]
        );
        for iteration in 0..3 {
            if iteration == 1 {
                std::fs::write(&score_path, INPUT_REUSE.replace("3 - - -", "4 - - -")).unwrap();
            }
            let mut next = read(ReadInput {
                path: &score_path,
                bindings: &bindings,
                explicit: &explicit,
                data_root: &root,
                catalog,
                scanner: Path::new("unavailable-scanner"),
                sonalloy: Path::new("unavailable-sonalloy"),
                previous: Some(&session),
                unresolved: UnresolvedPlugins::Reject,
            })
            .expect("unchanged inputs must not probe");
            session = build(
                &mut next,
                Some(&session),
                &store,
                &mut staged,
                BuildMode::Stage,
            )
            .unwrap();
            let mut without_note_changes = session.clone();
            assert_eq!(
                without_note_changes.arrangement.midi_clips.len(),
                baseline.arrangement.midi_clips.len()
            );
            for (actual, expected) in without_note_changes
                .arrangement
                .midi_clips
                .iter_mut()
                .zip(&baseline.arrangement.midi_clips)
            {
                actual.notes = expected.notes.clone();
            }
            without_note_changes.arrangement.revision = baseline.arrangement.revision;
            without_note_changes.score_source.as_mut().unwrap().yaml =
                baseline.score_source.as_ref().unwrap().yaml.clone();
            assert_eq!(without_note_changes, baseline);
            if iteration > 0 {
                assert_ne!(
                    session.arrangement.midi_clips[0]
                        .notes
                        .iter()
                        .map(|note| note.note)
                        .collect::<Vec<_>>(),
                    baseline.arrangement.midi_clips[0]
                        .notes
                        .iter()
                        .map(|note| note.note)
                        .collect::<Vec<_>>()
                );
            }
        }

        let changed = INPUT_REUSE.replace("\"Cutoff\":0.5", "\"Cutoff\":0.6");
        std::fs::write(&score_path, &changed).unwrap();
        let error = match read(ReadInput {
            path: &score_path,
            bindings: &bindings,
            explicit: &explicit,
            data_root: &root,
            catalog,
            scanner: Path::new("unavailable-scanner"),
            sonalloy: Path::new("unavailable-sonalloy"),
            previous: Some(&previous),
            unresolved: UnresolvedPlugins::Reject,
        }) {
            Ok(_) => panic!("changed params must probe the plugin"),
            Err(error) => error,
        };
        assert!(
            error.message.contains("scanner"),
            "unexpected error: {}",
            error.message
        );
        std::fs::write(&score_path, INPUT_REUSE).unwrap();
        let mut updated_entry = entry.clone();
        updated_entry.version = Some("2.0".into());
        riffra_catalog::plugins::catalog::save(
            &root,
            &ScanReport {
                root: root.to_string_lossy().into_owned(),
                started_at_ms: 1,
                finished_at_ms: 1,
                issues: Vec::new(),
                plugins: vec![updated_entry],
            },
        )
        .unwrap();
        let error = match read(ReadInput {
            path: &score_path,
            bindings: &bindings,
            explicit: &explicit,
            data_root: &root,
            catalog,
            scanner: Path::new("unavailable-scanner"),
            sonalloy: Path::new("unavailable-sonalloy"),
            previous: Some(&session),
            unresolved: UnresolvedPlugins::Reject,
        }) {
            Ok(_) => panic!("an updated plugin must be probed"),
            Err(error) => error,
        };
        assert!(
            error.message.contains("scanner"),
            "unexpected error: {}",
            error.message
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn production_build_imports_audio_clips_and_reuses_unchanged_assets() {
        let root = std::env::temp_dir().join(format!(
            "riffra-score-audio-{}",
            riffra_core::new_instance_id()
        ));
        let score_dir = root.join("music/song");
        std::fs::create_dir_all(score_dir.join("audio")).unwrap();
        std::fs::write(score_dir.join("audio/rain.wav"), one_sample_wav()).unwrap();
        let mut thunder = one_sample_wav();
        thunder.extend_from_slice(&[0, 0]);
        let thunder_len = thunder.len() as u32;
        thunder[40..44].copy_from_slice(&(thunder_len - 44).to_le_bytes());
        thunder[4..8].copy_from_slice(&(thunder_len - 8).to_le_bytes());
        std::fs::write(score_dir.join("audio/thunder.wav"), thunder).unwrap();
        let score_path = score_dir.join("score.yaml");
        let store = store(&root);
        let yaml = with_audio_clip(PRODUCTION);
        let mut document = production_document(&yaml);
        document.path = score_path.clone();
        validate_audio(&document.plan, &score_dir, &mut document.dependencies).unwrap();
        let mut staged = new_staged(&root);
        let session =
            build(&mut document, None, &store, &mut staged, BuildMode::Stage).expect("audio build");

        assert_eq!(session.arrangement.audio_clips.len(), 2);
        let rain = session
            .arrangement
            .audio_clips
            .iter()
            .find(|clip| clip.name == "rain")
            .expect("rain clip");
        let thunder = session
            .arrangement
            .audio_clips
            .iter()
            .find(|clip| clip.name == "thunder")
            .expect("thunder clip");
        let ambience = session
            .arrangement
            .tracks
            .iter()
            .find(|track| track.name == "ambience")
            .expect("ambience track");
        let ambience2 = session
            .arrangement
            .tracks
            .iter()
            .find(|track| track.name == "ambience2")
            .expect("ambience2 track");
        assert_eq!(rain.track_id, ambience.id);
        assert_eq!(thunder.track_id, ambience2.id);
        assert_eq!(rain.start_tick.0, 0);
        assert_eq!(rain.source_sample_rate, 44_100);
        assert_eq!(rain.source_range.start, 0);
        assert_eq!(rain.source_range.end, 1);
        assert_eq!(rain.timeline_duration.frames, 1);
        assert_eq!(thunder.timeline_duration.frames, 2);
        assert_eq!(staged.assets.len(), 2);
        let rain_asset = rain.asset_id.clone();
        let thunder_asset = thunder.asset_id.clone();
        assert!(
            riffra_host::load(&LibraryDb::open(&root).unwrap(), &rain_asset)
                .unwrap()
                .is_some()
        );
        assert!(
            riffra_host::load(&LibraryDb::open(&root).unwrap(), &thunder_asset)
                .unwrap()
                .is_some()
        );

        let mut second = production_document(&yaml);
        second.path = score_path.clone();
        validate_audio(&second.plan, &score_dir, &mut second.dependencies).unwrap();
        let mut unchanged = new_staged(&root);
        let rebuilt = build(
            &mut second,
            Some(&session),
            &store,
            &mut unchanged,
            BuildMode::Stage,
        )
        .expect("audio rebuild");
        assert!(unchanged.assets.is_empty());
        let rebuilt_rain = rebuilt
            .arrangement
            .audio_clips
            .iter()
            .find(|clip| clip.name == "rain")
            .expect("rain rebuild");
        assert_eq!(rebuilt_rain.id, rain.id);
        assert_eq!(rebuilt_rain.asset_id, rain_asset);
        let rebuilt_thunder = rebuilt
            .arrangement
            .audio_clips
            .iter()
            .find(|clip| clip.name == "thunder")
            .expect("thunder rebuild");
        assert_eq!(rebuilt_thunder.asset_id, thunder_asset);

        let renamed_yaml = yaml.replace("\"id\":\"rain\"", "\"id\":\"rain-renamed\"");
        assert_ne!(renamed_yaml, yaml);
        let mut renamed = production_document(&renamed_yaml);
        renamed.path = score_path.clone();
        validate_audio(&renamed.plan, &score_dir, &mut renamed.dependencies).unwrap();
        let mut renamed_staged = new_staged(&root);
        let rebuilt = build(
            &mut renamed,
            Some(&rebuilt),
            &store,
            &mut renamed_staged,
            BuildMode::Stage,
        )
        .expect("renamed clip rebuild");
        assert!(
            renamed_staged.assets.is_empty(),
            "a renamed clip reuses the existing content asset"
        );
        let renamed_rain = rebuilt
            .arrangement
            .audio_clips
            .iter()
            .find(|clip| clip.name == "rain-renamed")
            .expect("renamed rain");
        assert_ne!(renamed_rain.id, rain.id);
        assert_eq!(renamed_rain.asset_id, rain_asset);

        let mut changed_wav = one_sample_wav();
        changed_wav.extend_from_slice(&[1, 0]);
        let changed_data = changed_wav.len() as u32 - 44;
        changed_wav[40..44].copy_from_slice(&changed_data.to_le_bytes());
        let riff_len = changed_wav.len() as u32 - 8;
        changed_wav[4..8].copy_from_slice(&riff_len.to_le_bytes());
        std::fs::write(score_dir.join("audio/rain.wav"), changed_wav).unwrap();
        let mut third = production_document(&yaml);
        third.path = score_path.clone();
        validate_audio(&third.plan, &score_dir, &mut third.dependencies).unwrap();
        let mut replaced = new_staged(&root);
        let rebuilt = build(
            &mut third,
            Some(&rebuilt),
            &store,
            &mut replaced,
            BuildMode::Stage,
        )
        .expect("changed audio rebuild");
        assert_eq!(replaced.assets.len(), 1);
        let replaced_rain = rebuilt
            .arrangement
            .audio_clips
            .iter()
            .find(|clip| clip.name == "rain")
            .expect("changed rain");
        assert_eq!(replaced_rain.id, rain.id);
        assert_ne!(replaced_rain.asset_id, rain_asset);
        let replaced_thunder = rebuilt
            .arrangement
            .audio_clips
            .iter()
            .find(|clip| clip.name == "thunder")
            .expect("unchanged thunder");
        assert_eq!(replaced_thunder.asset_id, thunder_asset);
        assert!(
            riffra_host::load(&LibraryDb::open(&root).unwrap(), &rain_asset)
                .unwrap()
                .is_some()
        );

        let mut validated = production_document(&yaml);
        validated.path = score_path;
        validate_audio(&validated.plan, &score_dir, &mut validated.dependencies).unwrap();
        let mut dry = new_staged(&root);
        build(&mut validated, None, &store, &mut dry, BuildMode::Validate)
            .expect("audio validation");
        assert!(dry.assets.is_empty(), "validation stages no asset");

        drop(replaced);
        drop(unchanged);
        drop(dry);
        drop(staged);
        let _ = std::fs::remove_dir_all(root);
    }

    fn with_automation(score: &str) -> String {
        score.replace(
            r#""master":{"gain_db":-1,"effects":[{"id":"limiter","vst3":{"plugin":"Limiter"}}]}"#,
            r#""master":{"gain_db":-1,"effects":[{"id":"limiter","vst3":{"plugin":"Limiter"}}]},
            "automation":[
                {"target":{"instrument":"bass","parameter":"volume"},"section":"verse","interpolation":"linear","points":[{"at":{"bar":1,"step":1},"value":-3},{"at":{"bar":1,"step":5},"value":-8}]},
                {"target":{"bus":"rhythm","parameter":"gain"},"section":"verse","points":[{"at":{"bar":1,"step":1},"value":-2}]},
                {"target":{"master":true,"parameter":"gain"},"section":"verse","points":[{"at":{"bar":1,"step":1},"value":-6}]},
                {"target":{"send":{"instrument":"bass","bus":"room"}},"section":"verse","points":[{"at":{"bar":1,"step":1},"value":-20}]},
                {"target":{"sidechain":{"from":"drums","to":{"instrument":"bass","effect":"duck"}}},"section":"verse","points":[{"at":{"bar":1,"step":1},"value":-4}]}
            ]"#,
        )
    }

    #[test]
    fn production_build_generates_explicit_mix_automation() {
        let root = std::env::temp_dir().join(format!(
            "riffra-score-automation-{}",
            riffra_core::new_instance_id()
        ));
        let store = store(&root);
        let yaml = with_automation(PRODUCTION);
        let mut document = production_document(&yaml);
        let mut staged = new_staged(&root);
        let session = build(&mut document, None, &store, &mut staged, BuildMode::Stage)
            .expect("automation build");

        let bass_track = session
            .arrangement
            .tracks
            .iter()
            .find(|track| track.score_instrument.as_deref() == Some("bass"))
            .expect("bass track");
        let volume = session
            .arrangement
            .automation_lanes
            .iter()
            .filter(|lane| {
                lane.target
                    == AutomationTarget::TrackMix {
                        track_id: bass_track.id.clone(),
                        parameter: TrackMixParameter::Volume,
                    }
            })
            .collect::<Vec<_>>();
        assert_eq!(volume.len(), 1);
        assert_eq!(volume[0].interpolation, AutomationInterpolation::Linear);
        assert_eq!(
            volume[0]
                .points
                .iter()
                .map(|point| (point.tick.0, point.value))
                .collect::<Vec<_>>(),
            [(0, -3.0), (u64::from(document.plan.ticks_per_beat), -8.0)]
        );
        assert!(session.arrangement.automation_lanes.iter().any(|lane| {
            lane.target == AutomationTarget::MasterGain && lane.points[0].value == -6.0
        }));
        let rhythm = session
            .arrangement
            .mixer
            .buses
            .iter()
            .find(|bus| bus.name == "rhythm")
            .expect("rhythm bus");
        assert!(session.arrangement.automation_lanes.iter().any(|lane| {
            lane.target
                == AutomationTarget::BusMix {
                    bus_id: rhythm.id.clone(),
                    parameter: BusMixParameter::Gain,
                }
        }));
        assert!(session.arrangement.automation_lanes.iter().any(|lane| {
            lane.target
                == AutomationTarget::SendLevel {
                    send_id: session.arrangement.mixer.sends[0].id.clone(),
                }
        }));
        assert!(session.arrangement.automation_lanes.iter().any(|lane| {
            lane.target
                == AutomationTarget::SidechainSendLevel {
                    sidechain_send_id: session.arrangement.mixer.sidechain_sends[0].id.clone(),
                }
        }));

        let lane_id = volume[0].id.clone();
        let point_ids = volume[0]
            .points
            .iter()
            .map(|point| point.id.clone())
            .collect::<Vec<_>>();
        let mut second = production_document(&yaml.replace(
            "[{\"at\":{\"bar\":1,\"step\":1},\"value\":-3}",
            "[{\"at\":{\"bar\":1,\"step\":1},\"value\":-5}",
        ));
        let rebuilt = build(
            &mut second,
            Some(&session),
            &store,
            &mut staged,
            BuildMode::Stage,
        )
        .expect("automation rebuild");
        let changed = rebuilt
            .arrangement
            .automation_lanes
            .iter()
            .find(|lane| lane.id == lane_id)
            .expect("automation lane identity");
        assert_eq!(
            changed
                .points
                .iter()
                .map(|point| point.id.clone())
                .collect::<Vec<_>>(),
            point_ids
        );
        assert_eq!(changed.points[0].value, -5.0);
        assert!(session.score_owned_difference(&rebuilt).is_some());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn device_automation_targets_the_canonical_instrument_and_effect() {
        let root = std::env::temp_dir().join(format!(
            "riffra-score-device-automation-{}",
            riffra_core::new_instance_id()
        ));
        let store = store(&root);
        let mut base = production_document(PRODUCTION);
        let mut staged = new_staged(&root);
        let session =
            build(&mut base, None, &store, &mut staged, BuildMode::Stage).expect("base build");
        let yaml = PRODUCTION.replace(
            r#""master":{"gain_db":-1,"effects":[{"id":"limiter","vst3":{"plugin":"Limiter"}}]}"#,
            r#""master":{"gain_db":-1,"effects":[{"id":"limiter","vst3":{"plugin":"Limiter"}}]},
            "automation":[
                {"target":{"source":"bass","parameter":"Cutoff"},"section":"verse","points":[{"at":{"bar":1,"step":1},"value":0.1}]},
                {"target":{"effect":{"instrument":"bass","id":"duck"},"parameter":"Mix"},"section":"verse","interpolation":"linear","points":[{"at":{"bar":1,"step":1},"value":0.2},{"at":{"bar":1,"step":5},"value":0.8}]}
            ]"#,
        );
        let document = production_document(&yaml);
        let mut instrument_tracks = BTreeMap::<String, Vec<TrackId>>::new();
        let mut kit_tracks = BTreeMap::<String, TrackId>::new();
        for track in &session.arrangement.tracks {
            let Some(id) = track.score_instrument.as_deref() else {
                continue;
            };
            if let Some(kit) = id
                .strip_prefix("kit:")
                .filter(|kit| document.plan.kits.contains_key(*kit))
            {
                kit_tracks.insert(kit.to_owned(), track.id.clone());
            } else {
                instrument_tracks
                    .entry(id.to_owned())
                    .or_default()
                    .push(track.id.clone());
            }
        }
        let bass_track = session
            .arrangement
            .tracks
            .iter()
            .find(|track| track.score_instrument.as_deref() == Some("bass"))
            .expect("bass track");
        let bass_device = bass_track
            .instrument
            .as_ref()
            .expect("bass instrument")
            .id
            .clone();
        let mut resolved = BTreeMap::new();
        resolved.insert(
            0,
            ScoreAutomationResolution {
                parameter_id: "bass-cutoff".into(),
                values: vec![0.1],
            },
        );
        resolved.insert(
            1,
            ScoreAutomationResolution {
                parameter_id: "duck-mix".into(),
                values: vec![0.2, 0.8],
            },
        );
        let structure = AutomationStructure {
            plan: &document.plan,
            resolved: &resolved,
            unresolved: &BTreeSet::new(),
            instrument_tracks: &instrument_tracks,
            kit_tracks: &kit_tracks,
            tracks: &session.arrangement.tracks,
            mixer: &session.arrangement.mixer,
        };
        let lanes = build_automation(&structure, None).unwrap();
        assert!(lanes.iter().any(|lane| {
            lane.target
                == AutomationTarget::DeviceParameter {
                    device_id: bass_device.clone(),
                    parameter_id: "bass-cutoff".into(),
                }
                && lane.points[0].value == 0.1
        }));
        assert!(lanes.iter().any(|lane| {
            lane.target
                == AutomationTarget::DeviceParameter {
                    device_id: "score:device:instrument:bass:effect:duck"
                        .try_into()
                        .unwrap(),
                    parameter_id: "duck-mix".into(),
                }
                && lane
                    .points
                    .iter()
                    .map(|point| point.value)
                    .collect::<Vec<_>>()
                    == [0.2, 0.8]
        }));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn rebuilding_keeps_project_identity_and_device_ids() {
        let root = std::env::temp_dir().join(format!(
            "riffra-score-rebuild-{}",
            riffra_core::new_instance_id()
        ));
        let store = store(&root);
        let mut first = document(SCORE);
        let mut staged = new_staged(&root);
        let session =
            build(&mut first, None, &store, &mut staged, BuildMode::Stage).expect("initial build");
        let session_id = session.session_id.clone();
        let track = session.arrangement.tracks[0].clone();
        let device = track.instrument.as_ref().expect("device").id.clone();
        let clip = session.arrangement.midi_clips[0].id.clone();

        let changed = SCORE.replace("3 - - -", "4 - - -");
        let mut second = document(&changed);
        let rebuilt = build(
            &mut second,
            Some(&session),
            &store,
            &mut staged,
            BuildMode::Stage,
        )
        .expect("rebuild");

        assert_eq!(rebuilt.session_id, session_id);
        assert_eq!(rebuilt.arrangement.tracks[0].id, track.id);
        assert_eq!(
            rebuilt.arrangement.tracks[0]
                .instrument
                .as_ref()
                .expect("device")
                .id,
            device
        );
        assert_eq!(rebuilt.arrangement.midi_clips[0].id, clip);
        assert_eq!(notes(&rebuilt)[1].1, 65);
        assert_ne!(notes(&session)[1].1, 65);
        assert_eq!(&*rebuilt.score_source.as_ref().unwrap().yaml, changed);
        assert!(
            staged.snapshots.is_empty() && staged.assets.is_empty(),
            "built-in sources stage no snapshot"
        );
        assert!(session.score_owned_difference(&rebuilt).is_some());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn rebuilding_only_the_score_text_keeps_the_performance_identical() {
        let root = std::env::temp_dir().join(format!(
            "riffra-score-text-{}",
            riffra_core::new_instance_id()
        ));
        let store = store(&root);
        let mut first = document(SCORE);
        let mut staged = new_staged(&root);
        let session =
            build(&mut first, None, &store, &mut staged, BuildMode::Stage).expect("initial build");

        let mut second = document(&format!(
            "{SCORE}
# Only the text changed."
        ));
        let rebuilt = build(
            &mut second,
            Some(&session),
            &store,
            &mut staged,
            BuildMode::Stage,
        )
        .expect("text-only rebuild");

        assert!(session.score_owned_difference(&rebuilt).is_none());
        assert_eq!(rebuilt.arrangement.regions, session.arrangement.regions);
        assert_eq!(
            rebuilt.arrangement.midi_clips[0].id,
            session.arrangement.midi_clips[0].id
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn rebuild_keeps_lead_identity_when_an_instrument_is_inserted() {
        let root = std::env::temp_dir().join(format!(
            "riffra-score-pair-{}",
            riffra_core::new_instance_id()
        ));
        let store = store(&root);
        let yaml = SCORE.replace(
            r#""instruments":{"lead":{"preset":"TEST/001-lead"}}"#,
            r#""instruments":{"lead":{"preset":"TEST/001-lead"},"pad":{"preset":"TEST/002-pad"}}"#,
        );
        let mut first = document(&yaml);
        let mut staged = new_staged(&root);
        let session =
            build(&mut first, None, &store, &mut staged, BuildMode::Stage).expect("initial build");
        let lead = session
            .arrangement
            .tracks
            .iter()
            .find(|track| track.score_instrument.as_deref() == Some("lead"))
            .expect("lead track")
            .clone();
        let lead_device = lead.instrument.as_ref().expect("device").id.clone();

        // Moving the lead lane behind a new instrument keeps its identity.
        let mut inserted = document(&yaml.replace(
            r#""instruments":{"lead""#,
            r#""instruments":{"bass":{"preset":"TEST/003-bass"},"lead""#,
        ));
        let rebuilt = build(
            &mut inserted,
            Some(&session),
            &store,
            &mut staged,
            BuildMode::Stage,
        )
        .expect("lane insertion rebuild");
        let rebuilt_lead = rebuilt
            .arrangement
            .tracks
            .iter()
            .find(|track| track.score_instrument.as_deref() == Some("lead"))
            .expect("lead track");
        assert_eq!(rebuilt_lead.id, lead.id);
        assert_eq!(
            rebuilt_lead.instrument.as_ref().expect("device").id,
            lead_device
        );
        assert_eq!(rebuilt.arrangement.tracks.len(), 3);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn score_ids_number_new_lanes_around_kept_ids_and_reuse_replaced_ones() {
        // Arrange
        let mut kept = Track::instrument("score:track:lead".try_into().unwrap(), "lead".into());
        kept.instrument = Some(
            TrackInstrument::vst3(
                "score:device:lead:source".try_into().unwrap(),
                "Lead".into(),
                "/plugins/Lead.vst3".into(),
            )
            .unwrap(),
        );
        kept.score_instrument = Some("lead".into());
        let claims = BTreeMap::from([(0, &kept)]);
        let mut ids = ScoreIds::kept(&claims);

        // Act
        let lane = ids.lane("lead").unwrap();
        let replacement = ids
            .replace_source(kept.instrument.as_ref(), "lead")
            .unwrap();

        // Assert: a new lane numbers around the kept ids, and a replaced device
        // frees its id for the rule.
        assert_eq!(
            (lane.track.as_str(), lane.source.as_str()),
            ("score:track:lead:2", "score:device:lead:2:source")
        );
        assert_eq!(replacement.as_str(), "score:device:lead:source");
    }

    #[test]
    fn rebuild_keeps_a_user_snapshot_whose_definition_is_unchanged() {
        let root = std::env::temp_dir().join(format!(
            "riffra-score-snapshot-{}",
            riffra_core::new_instance_id()
        ));
        let definitions = root.join("definitions");
        let snapshot_id = riffra_core::new_instance_id();
        let snapshot = root.join("project-instruments").join(&snapshot_id);
        std::fs::create_dir_all(&definitions).unwrap();
        std::fs::create_dir_all(&snapshot).unwrap();
        std::fs::write(definitions.join("lead.json"), r#"{"name":"Lead"}"#).unwrap();
        std::fs::write(snapshot.join("definition.json"), r#"{"name":"Lead"}"#).unwrap();
        let store = store(&root);
        let mut first = document(SCORE);
        let mut staged = new_staged(&root);
        let mut session =
            build(&mut first, None, &store, &mut staged, BuildMode::Stage).expect("initial build");
        let snapshot_name = snapshot_id.clone();
        session.arrangement.tracks[0].instrument = Some(
            TrackInstrument::user_snapshot(
                "score:instrument".try_into().unwrap(),
                "Lead".into(),
                format!("user:{}", riffra_core::new_instance_id()),
                snapshot_id.clone(),
                r#"{"name":"Lead"}"#.into(),
            )
            .unwrap(),
        );
        let device = session.arrangement.tracks[0]
            .instrument
            .as_ref()
            .unwrap()
            .id
            .clone();

        let mut second = document(SCORE);
        second.sources.insert(
            "lead".into(),
            Source {
                definition: definitions.join("lead.json"),
                name: "Lead".into(),
                report: report(),
                built_in: None,
            },
        );
        let rebuilt = build(
            &mut second,
            Some(&session),
            &store,
            &mut staged,
            BuildMode::Stage,
        )
        .expect("a matching snapshot is reused");

        assert!(
            staged.snapshots.is_empty() && staged.assets.is_empty(),
            "no new snapshot is staged"
        );
        assert_eq!(
            rebuilt.arrangement.tracks[0]
                .instrument
                .as_ref()
                .unwrap()
                .id,
            device
        );
        assert!(matches!(
            rebuilt.arrangement.tracks[0].instrument.as_ref().unwrap().source,
            TrackInstrumentSource::Internal {
                resource: InternalInstrumentResource::UserSnapshot { ref snapshot_id, .. },
                ..
            } if *snapshot_id == snapshot_name
        ));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn source_changes_are_detected_from_dependency_content() {
        let root = std::env::temp_dir().join(format!(
            "riffra-score-dependencies-{}",
            riffra_core::new_instance_id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let library = root.join("state.json");
        std::fs::write(&library, "one").unwrap();
        let mut dependencies = Dependencies::new();
        record_dependency(&mut dependencies, &library).unwrap();
        let outcome = ScoreOutcome {
            session: CreativeSession::new(1),
            yaml_changed: false,
            changed: false,
            link_changed: false,
            inputs_changed: false,
            diagnostics: Vec::new(),
            dependencies,
            staged: new_staged(&root),
        };
        assert!(!outcome.source_changed());
        std::fs::write(&library, "two").unwrap();
        assert!(outcome.source_changed());
        std::fs::remove_file(&library).unwrap();
        assert!(outcome.source_changed());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn rebuild_decisions_distinguish_performance_body_and_link_changes() {
        let mut session = CreativeSession::new(1);
        session.score_source = Some(ScoreSource {
            file_name: "song.yaml".into(),
            yaml: "meta: {}".into(),
            path: Some("/scores/song.yaml".into()),
            bindings: BTreeMap::from([("lead".into(), "/definitions/lead.json".into())]),
            production_inputs: BTreeMap::new(),
        });

        // A rebuild that finds no change stores nothing.
        let unchanged = ScoreOutcome {
            session: session.clone(),
            yaml_changed: false,
            changed: false,
            link_changed: false,
            inputs_changed: false,
            diagnostics: Vec::new(),
            dependencies: Dependencies::new(),
            staged: new_staged(Path::new("")),
        };
        assert!(unchanged.candidate(&session).is_none());

        // Relinking to an identical body keeps the performance and revision.
        let mut relinked = session.clone();
        relinked.score_source.as_mut().unwrap().path = Some("/scores/moved.yaml".into());
        assert!(link_changed(&session, &relinked));
        let outcome = ScoreOutcome {
            session: relinked,
            yaml_changed: false,
            changed: false,
            link_changed: true,
            inputs_changed: false,
            diagnostics: Vec::new(),
            dependencies: Dependencies::new(),
            staged: new_staged(Path::new("")),
        };
        let candidate = outcome.candidate(&session).expect("a link change commits");
        assert_eq!(candidate.arrangement.revision, session.arrangement.revision);
        assert_eq!(
            candidate.score_source.as_ref().unwrap().path.as_deref(),
            Some("/scores/moved.yaml")
        );

        // A changed input fingerprint is recorded even when the performance is identical.
        let mut inputs = session.clone();
        inputs
            .score_source
            .as_mut()
            .unwrap()
            .production_inputs
            .insert(
                "instruments.lead.source".into(),
                ScoreProductionInput {
                    fingerprint: "new-input".into(),
                    state_fingerprint: "new-state".into(),
                    automation: Vec::new(),
                },
            );
        let outcome = ScoreOutcome {
            session: inputs,
            yaml_changed: false,
            changed: false,
            link_changed: false,
            inputs_changed: true,
            diagnostics: Vec::new(),
            dependencies: Dependencies::new(),
            staged: new_staged(Path::new("")),
        };
        let candidate = outcome
            .candidate(&session)
            .expect("a fingerprint change commits");
        assert_eq!(
            candidate
                .score_source
                .as_ref()
                .unwrap()
                .production_inputs
                .get("instruments.lead.source")
                .map(|input| input.fingerprint.as_str()),
            Some("new-input")
        );
        assert_eq!(candidate.arrangement.revision, session.arrangement.revision);
        assert!(candidate.score_owned_difference(&session).is_none());
    }
}
