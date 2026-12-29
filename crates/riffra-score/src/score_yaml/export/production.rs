//! Score production content: instruments, effects, and mix.

use super::{
    Export, ExportError, ExportFile, PanLaw, SongSection, TrackRole, add_file, copy_package,
    instrument_of, omit, pan_law, rational, track_score_id, unique_id,
};
use crate::score::production::{param_value_json, rounded};
use riffra_api::output::{PluginRole, PluginStateSnapshot};
use riffra_core::{
    AutomationInterpolation, AutomationTarget, BusMixParameter, DeviceId, EffectDevice,
    EffectDeviceSource, InternalParameterSpec, MixBusKind, SendPosition, TrackInstrumentSource,
    TrackMixParameter,
};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// Writes every production declaration of the Score document.
///
/// # Errors
/// Returns an error when a plugin or instrument cannot be expressed.
pub(super) fn apply(
    export: &mut Export<'_>,
    document: &mut Map<String, Value>,
) -> Result<(), ExportError> {
    meta(export, document);
    form(export, document);
    time_changes(export, document);
    let ids = MixIds::new(export);
    let (instruments, kits) = instruments(export, &ids)?;
    if instruments.is_empty() {
        return Err(ExportError::new(
            "the Project has no instrument the Score can express",
        ));
    }
    document.insert("instruments".into(), Value::Object(instruments));
    if !kits.is_empty() {
        document.insert("kits".into(), Value::Object(kits));
    }
    mix(export, document, &ids)?;
    Ok(())
}

fn meta(export: &mut Export<'_>, document: &mut Map<String, Value>) {
    let session = export.session;
    let mut meta = Map::new();
    meta.insert(
        "title".into(),
        Value::String(
            session
                .project_name
                .clone()
                .filter(|name| !name.trim().is_empty())
                .unwrap_or_else(|| "Untitled".into()),
        ),
    );
    if let Some(section) = export.sections.first() {
        meta.insert("bpm".into(), json!(section.bpm));
        meta.insert(
            "meter".into(),
            Value::String(format!("{}/{}", section.meter.0, section.meter.1)),
        );
    }
    if session.settings.mixdown.fade_out_seconds > 0.0 {
        meta.insert(
            "fade_out_seconds".into(),
            json!(session.settings.mixdown.fade_out_seconds),
        );
    }
    if let Some(mastering) = &session.settings.mixdown.mastering {
        if (-70.0..=-5.0).contains(&mastering.integrated_lufs)
            && (-9.0..=0.0).contains(&mastering.true_peak_db)
            && mastering.loudness_range_lu.is_none_or(|range| range >= 0.0)
        {
            let mut master = json!({
                "target_lufs": mastering.integrated_lufs,
                "max_true_peak_db": mastering.true_peak_db,
            });
            if let Some(range) = mastering.loudness_range_lu {
                master["target_lra_lu"] = json!(range);
            }
            meta.insert("master".into(), master);
        } else {
            omit(
                &mut export.omissions,
                "mixdown mastering",
                "the loudness targets are outside the Score range",
            );
        }
    }
    document.insert("meta".into(), Value::Object(meta));
}

fn form(export: &mut Export<'_>, document: &mut Map<String, Value>) {
    let ppq = export.ppq;
    let mut entries = Vec::with_capacity(export.sections.len());
    for (index, section) in export.sections.iter().enumerate() {
        let mut entry = json!({
            "section": section.name,
            "bars": section.bars(),
            "tonic": section.tonic,
        });
        if let Some(scale) = &section.scale {
            entry["scale"] = json!(scale);
        }
        let previous = index
            .checked_sub(1)
            .map(|previous| &export.sections[previous])
            .unwrap_or(section);
        if previous.bpm.to_bits() != section.bpm.to_bits() {
            entry["bpm"] = json!(section.bpm);
        }
        if previous.meter != section.meter {
            entry["meter"] = json!(format!("{}/{}", section.meter.0, section.meter.1));
        }
        if let Some(last) = section.last_bar_quarters(ppq) {
            entry["last_bar_quarters"] = Value::String(last);
        }
        entries.push(entry);
    }
    document.insert("form".into(), Value::Array(entries));
}

fn time_changes(export: &mut Export<'_>, document: &mut Map<String, Value>) {
    let starts = export
        .sections
        .iter()
        .map(|section| section.start_tick)
        .collect::<BTreeSet<_>>();
    // Song-absolute bar number of each section's first bar.
    let mut bar_bases = Vec::with_capacity(export.sections.len());
    let mut base = 0usize;
    for section in &export.sections {
        bar_bases.push(base);
        base += section.bars();
    }
    let mut changes = Vec::new();
    let mut previous = export.sections.first().map(|section| section.bpm);
    for change in &export.session.arrangement.timebase.tempo_changes {
        if change.tick == 0 {
            previous = Some(change.bpm);
            continue;
        }
        if previous.is_some_and(|bpm| bpm.to_bits() == change.bpm.to_bits()) {
            continue;
        }
        if starts.contains(&change.tick) {
            previous = Some(change.bpm);
            continue;
        }
        previous = Some(change.bpm);
        let Some(index) = export.sections.iter().position(|section| {
            change.tick >= section.start_tick && change.tick < section.end_tick
        }) else {
            continue;
        };
        let section = &export.sections[index];
        let bar_index = section
            .bar_starts
            .iter()
            .rposition(|start| *start <= change.tick)
            .unwrap_or(0);
        let bar = bar_bases[index] + bar_index + 1;
        let offset = change.tick - section.bar_starts[bar_index];
        let steps = i128::from(offset) * 4;
        let at = if steps % i128::from(export.ppq.max(1)) == 0 {
            json!({"bar": bar, "step": u64::try_from(steps / i128::from(export.ppq.max(1))).unwrap_or(0) + 1})
        } else {
            json!({"bar": bar, "offset_quarters": rational(offset, export.ppq)})
        };
        changes.push(json!({"at": at, "bpm": change.bpm}));
    }
    if !changes.is_empty() {
        document.insert("time_changes".into(), Value::Array(changes));
    }
}

/// The instrument and kit mappings of one Score document.
type Declarations = (Map<String, Value>, Map<String, Value>);

/// Adds one instrument declaration, refusing to overwrite another.
fn declare(
    instruments: &mut Map<String, Value>,
    id: &str,
    value: Value,
) -> Result<(), ExportError> {
    if instruments.contains_key(id) {
        return Err(ExportError::new(format!(
            "two Score instruments share the ID {id}"
        )));
    }
    instruments.insert(id.to_owned(), value);
    Ok(())
}

/// Reports an instrument that is bypassed in the Project.
fn report_bypassed(
    export: &mut Export<'_>,
    track_name: &str,
    instrument: &riffra_core::TrackInstrument,
) {
    if instrument.bypassed {
        omit(
            &mut export.omissions,
            format!("track \"{track_name}\" / instrument"),
            "a bypassed instrument cannot be written",
        );
    }
}

/// Builds the instrument and kit declarations.
fn instruments(export: &mut Export<'_>, ids: &MixIds) -> Result<Declarations, ExportError> {
    let mut instruments = Map::new();
    let mut kits = Map::new();
    for index in 0..export.tracks.len() {
        let track = export.tracks[index].clone();
        match &track.role {
            TrackRole::Instrument => {
                let Some(instrument) = instrument_of(track.track) else {
                    continue;
                };
                let mut declaration = Map::new();
                source(
                    export,
                    &track.id,
                    track.source_id(),
                    instrument,
                    &mut declaration,
                )?;
                report_bypassed(export, &track.track.name, instrument);
                let (gain, pan) =
                    pan_law(track.track.pan_law, track.track.gain_db, track.track.pan);
                declaration.insert("gain_db".into(), json!(gain));
                declaration.insert("pan".into(), json!(pan));
                declaration.insert(
                    "effects".into(),
                    Value::Array(effects(
                        export,
                        ids,
                        &format!("instruments/{}", track.id),
                        &track.track.effects,
                    )?),
                );
                if !track.track.external_audio_source_track_ids.is_empty() {
                    let sources = track
                        .track
                        .external_audio_source_track_ids
                        .iter()
                        .filter_map(|id| track_score_id(export, id))
                        .collect::<Vec<_>>();
                    if sources.len() == 1 {
                        declaration.insert("audio_input".into(), json!(sources[0]));
                    } else {
                        omit(
                            &mut export.omissions,
                            format!("track \"{}\" / audio input", track.track.name),
                            "the Score can name only one external audio input",
                        );
                    }
                }
                inherited_instrument(export, track.source_id(), &mut declaration);
                declare(&mut instruments, &track.id, Value::Object(declaration))?;
            }
            TrackRole::Kit(kit) => {
                let Some(instrument) = instrument_of(track.track) else {
                    continue;
                };
                report_bypassed(export, &track.track.name, instrument);
                let TrackInstrumentSource::Vst3(plugin) = &instrument.source else {
                    return Err(ExportError::new(format!(
                        "kit \"{kit}\" does not host a VST3 instrument"
                    )));
                };
                let source_kit = track.source_id();
                let mut source = json!({
                    "vst3": vst3_spec(export, &format!("kits/{kit}"), kit, plugin)?,
                });
                if let Some(source_kit) = source_kit {
                    if let Some(role) = export.original.as_ref().and_then(|original| {
                        original.field(&["kits", source_kit, "source", "role"])
                    }) {
                        source["role"] = role.clone();
                    }
                    if let Some(declarations) = export
                        .original
                        .as_ref()
                        .and_then(|original| original.articulations(source_kit))
                    {
                        let declarations =
                            used_articulations(declarations, export.written_articulations.get(kit));
                        if declarations
                            .as_object()
                            .is_some_and(|object| !object.is_empty())
                        {
                            source["articulations"] = declarations;
                        }
                    }
                }
                kits.insert(
                    kit.clone(),
                    json!({
                        "source": source,
                        "effects": Value::Array(effects(
                            export,
                            ids,
                            &format!("kits/{kit}"),
                            &track.track.effects,
                        )?),
                    }),
                );
                for member in export.kits.get(kit).map(Vec::as_slice).unwrap_or_default() {
                    let mut member_spec = json!({
                        "kit": kit,
                        "trigger_note_midi": member.trigger,
                    });
                    if let (Some(original), Some(source)) =
                        (export.original.as_ref(), member.source.as_deref())
                    {
                        if let Some(role) = original.field(&["instruments", source, "role"]) {
                            member_spec["role"] = role.clone();
                        }
                        if let Some(sound) = original.field(&["instruments", source, "sound"]) {
                            member_spec["sound"] = sound.clone();
                        }
                    }
                    declare(&mut instruments, &member.id, member_spec)?;
                }
            }
            TrackRole::Audio => {
                let (gain, pan) =
                    pan_law(track.track.pan_law, track.track.gain_db, track.track.pan);
                declare(
                    &mut instruments,
                    &track.id,
                    json!({
                        "audio": true,
                        "gain_db": gain,
                        "pan": pan,
                        "effects": Value::Array(effects(
                            export,
                            ids,
                            &format!("instruments/{}", track.id),
                            &track.track.effects,
                        )?),
                    }),
                )?;
            }
        }
    }
    Ok((instruments, kits))
}

/// Keeps the articulation declarations the exported events use.
fn used_articulations(declarations: &Value, used: Option<&BTreeSet<String>>) -> Value {
    let Some(object) = declarations.as_object() else {
        return Value::Object(Map::new());
    };
    let needs_default = used.is_some_and(|used| {
        used.iter().any(|name| {
            object.get(name).is_some_and(|declaration| {
                declaration.get("mode").and_then(Value::as_str) == Some("latch")
            })
        })
    });
    let mut result = Map::new();
    for (name, declaration) in object {
        if used.is_some_and(|used| used.contains(name)) || (name == "default" && needs_default) {
            result.insert(name.clone(), declaration.clone());
        }
    }
    Value::Object(result)
}

/// Copies the declarations only the linked Score still knows.
fn inherited_instrument(
    export: &mut Export<'_>,
    id: Option<&str>,
    declaration: &mut Map<String, Value>,
) {
    let (Some(original), Some(id)) = (export.original.as_ref(), id) else {
        return;
    };
    for key in ["role", "sound"] {
        if let Some(value) = original.field(&["instruments", id, key]) {
            declaration.insert(key.into(), value.clone());
        }
    }
}

/// Resolves one instrument's source declaration.
fn source(
    export: &mut Export<'_>,
    id: &str,
    source_id: Option<&str>,
    instrument: &riffra_core::TrackInstrument,
    declaration: &mut Map<String, Value>,
) -> Result<(), ExportError> {
    match &instrument.source {
        TrackInstrumentSource::Internal {
            resource: riffra_core::InternalInstrumentResource::BuiltInPreset { preset_id },
            ..
        } => {
            export.catalog.resolve(preset_id).map_err(|error| {
                ExportError::new(format!("built-in preset {preset_id}: {error}"))
            })?;
            declaration.insert("preset".into(), json!(preset_id));
        }
        TrackInstrumentSource::Internal {
            resource: riffra_core::InternalInstrumentResource::UserSnapshot { snapshot_id, .. },
            ..
        } => {
            let root = export
                .data_root
                .join("project-instruments")
                .join(snapshot_id);
            let directory = format!("sounds/{id}");
            copy_package(export, &root, &directory)?;
            declaration.insert(
                "definition".into(),
                json!(format!("{directory}/definition.json")),
            );
        }
        TrackInstrumentSource::Vst3(plugin) => {
            let mut spec = json!({
                "vst3": vst3_spec(export, &format!("instruments/{id}"), id, plugin)?,
            });
            if let Some(declarations) = source_id.and_then(|source_id| {
                export
                    .original
                    .as_ref()
                    .and_then(|original| original.articulations(source_id))
            }) {
                let declarations =
                    used_articulations(declarations, export.written_articulations.get(id));
                if declarations
                    .as_object()
                    .is_some_and(|object| !object.is_empty())
                {
                    spec["articulations"] = declarations;
                }
            }
            declaration.insert("source".into(), spec);
        }
    }
    Ok(())
}

/// Builds one `source.vst3` declaration and its state file.
fn vst3_spec(
    export: &mut Export<'_>,
    scope: &str,
    id: &str,
    plugin: &riffra_core::Vst3Plugin,
) -> Result<Value, ExportError> {
    let entry = plugin_entry(export, plugin, PluginRole::Instrument, id)?;
    let mut vst3 = json!({"plugin": entry.name});
    if let Some(identifier) = &entry.identifier {
        vst3["identifier"] = json!(identifier);
    }
    if let Some(state) = state_file(export, scope, "instrument", &entry, plugin)? {
        vst3["state"] = json!(state);
    }
    Ok(vst3)
}

/// Resolves the plugin catalog entry of one VST3 device.
fn plugin_entry(
    export: &Export<'_>,
    plugin: &riffra_core::Vst3Plugin,
    role: PluginRole,
    subject: &str,
) -> Result<riffra_api::output::PluginEntry, ExportError> {
    if plugin.disabled_placeholder {
        return Err(ExportError::new(format!(
            "the device on \"{subject}\" is a disabled missing plugin"
        )));
    }
    let entry =
        riffra_catalog::plugins::catalog::validated_entry_at_path(export.data_root, &plugin.path)
            .map_err(|error| ExportError::new(format!("{subject}: {error}")))?;
    if entry.role != Some(role) {
        return Err(ExportError::new(format!(
            "plugin \"{}\" is not validated as {role:?}",
            entry.name
        )));
    }
    Ok(entry)
}

/// Writes one plugin state file and returns its Score path.
fn state_file(
    export: &mut Export<'_>,
    scope: &str,
    device: &str,
    entry: &riffra_api::output::PluginEntry,
    plugin: &riffra_core::Vst3Plugin,
) -> Result<Option<String>, ExportError> {
    let Some(identifier) = entry.identifier.clone() else {
        omit(
            &mut export.omissions,
            format!("plugin \"{}\"", entry.name),
            "the catalog entry has no stable identifier, so the plugin state cannot be stored",
        );
        return Ok(None);
    };
    let relative = format!("states/{scope}/{device}.json");
    let bytes = plugin_state_bytes(plugin, &identifier, entry)
        .map_err(|error| ExportError::new(format!("plugin state could not be encoded: {error}")))?;
    add_file(export, relative.clone(), ExportFile::Bytes(bytes))?;
    Ok(Some(relative))
}

/// Writes the state of one plugin into a song folder.
///
/// # Errors
/// Returns an error when the catalog entry has no stable identifier, the state
/// cannot be encoded, or the file cannot be written.
pub fn write_plugin_state_file(
    plugin: &riffra_core::Vst3Plugin,
    entry: &riffra_api::output::PluginEntry,
    path: &std::path::Path,
) -> Result<(), PluginStateWriteError> {
    let identifier = entry
        .identifier
        .as_deref()
        .ok_or_else(|| PluginStateWriteError::MissingIdentifier(entry.name.clone()))?;
    let bytes =
        plugin_state_bytes(plugin, identifier, entry).map_err(PluginStateWriteError::Encode)?;
    riffra_host::write_atomic(path, &bytes).map_err(|error| PluginStateWriteError::Write {
        path: path.display().to_string(),
        error,
    })
}

/// Encodes one plugin state in the form a Score stores beside its document.
fn plugin_state_bytes(
    plugin: &riffra_core::Vst3Plugin,
    identifier: &str,
    entry: &riffra_api::output::PluginEntry,
) -> Result<Vec<u8>, serde_json::Error> {
    serde_json::to_vec_pretty(&PluginStateSnapshot {
        schema_version: 2,
        plugin_identifier: identifier.to_owned(),
        plugin_path: entry.path.clone(),
        parameter_values: plugin.parameter_values.clone(),
        state_data: plugin.state_data.as_deref().map(str::to_owned),
    })
}

/// Why a plugin state file could not be written into a song folder.
#[derive(Debug, thiserror::Error)]
pub enum PluginStateWriteError {
    /// The catalog cannot name the plugin in a state file.
    #[error(
        "the plugin \"{0}\" has no stable identifier in the catalog, so its state cannot be stored"
    )]
    MissingIdentifier(String),
    /// The state could not be encoded.
    #[error("plugin state could not be encoded: {0}")]
    Encode(serde_json::Error),
    /// The state file could not be written.
    #[error("plugin state could not be written to {path}: {error}")]
    Write {
        path: String,
        #[source]
        error: std::io::Error,
    },
}

/// Assigns the Score ID of every effect in one chain, in order.
fn chain_ids(chain: &[EffectDevice]) -> Vec<(DeviceId, String)> {
    let mut used = BTreeSet::new();
    chain
        .iter()
        .map(|effect| {
            (
                effect.id.clone(),
                unique_id(&effect.name, "effect", &mut used),
            )
        })
        .collect()
}

/// Builds one effect chain declaration.
fn effects(
    export: &mut Export<'_>,
    ids: &MixIds,
    scope: &str,
    effects: &[EffectDevice],
) -> Result<Vec<Value>, ExportError> {
    let mut result = Vec::with_capacity(effects.len());
    for effect in effects {
        let (_, id) = &ids.effects[&effect.id];
        let mut declaration = json!({"id": id});
        match &effect.source {
            EffectDeviceSource::Vst3(plugin) => {
                let entry = plugin_entry(export, plugin, PluginRole::Effect, &effect.name)?;
                let mut vst3 = json!({"plugin": entry.name});
                if let Some(identifier) = &entry.identifier {
                    vst3["identifier"] = json!(identifier);
                }
                if let Some(state) =
                    state_file(export, scope, &format!("effects/{id}"), &entry, plugin)?
                {
                    vst3["state"] = json!(state);
                }
                declaration["vst3"] = vst3;
            }
            EffectDeviceSource::Internal(internal) => {
                declaration["native"] = crate::score::production::native_spec_json(
                    internal.effect_type,
                    &internal.params,
                );
            }
        }
        if effect.bypassed {
            declaration["bypassed"] = json!(true);
        }
        result.push(declaration);
    }
    Ok(result)
}

/// The Score IDs of the mixer and the owners of every effect device.
struct MixIds {
    buses: BTreeMap<String, String>,
    effects: BTreeMap<DeviceId, (ReferenceOwner, String)>,
}

impl MixIds {
    fn new(export: &Export<'_>) -> Self {
        let mut used = BTreeSet::new();
        let buses = export
            .session
            .arrangement
            .mixer
            .buses
            .iter()
            .map(|bus| (bus.id.clone(), unique_id(&bus.name, "bus", &mut used)))
            .collect::<BTreeMap<_, _>>();
        let mut effects = BTreeMap::new();
        for track in &export.tracks {
            let owner = match &track.role {
                TrackRole::Kit(kit) => ReferenceOwner::Kit(kit.clone()),
                _ => ReferenceOwner::Instrument(track.id.clone()),
            };
            for (device, id) in chain_ids(&track.track.effects) {
                effects.insert(device, (owner.clone(), id));
            }
        }
        for bus in &export.session.arrangement.mixer.buses {
            let owner = ReferenceOwner::Bus(buses[&bus.id].clone());
            for (device, id) in chain_ids(&bus.effects) {
                effects.insert(device, (owner.clone(), id));
            }
        }
        for (device, id) in chain_ids(&export.session.arrangement.mixer.master_effects) {
            effects.insert(device, (ReferenceOwner::Master, id));
        }
        Self { buses, effects }
    }
}

/// Builds the mixer, routing, and automation declarations.
fn mix(
    export: &mut Export<'_>,
    document: &mut Map<String, Value>,
    ids: &MixIds,
) -> Result<(), ExportError> {
    let mut mix = Map::new();
    let mut buses = Map::new();
    for bus in &export.session.arrangement.mixer.buses {
        let id = ids.buses[&bus.id].clone();
        let (gain, pan) = pan_law(bus.pan_law, bus.gain_db, bus.pan);
        buses.insert(
            id.clone(),
            json!({
                "kind": match bus.kind {
                    MixBusKind::Group => "group",
                    MixBusKind::Return => "return",
                },
                "gain_db": gain,
                "pan": pan,
                "effects": Value::Array(effects(
                    export,
                    ids,
                    &format!("buses/{id}"),
                    &bus.effects,
                )?),
            }),
        );
    }
    let mut tracks = Map::new();
    for track in &export.tracks {
        let mut declaration = Map::new();
        if let Some(output) = &track.track.output_bus_id {
            let Some(bus) = ids.buses.get(output) else {
                return Err(ExportError::new(format!(
                    "track \"{}\" routes to an undefined bus",
                    track.track.name
                )));
            };
            declaration.insert("output".into(), json!(bus));
        }
        let mut sends = Map::new();
        for send in export
            .session
            .arrangement
            .mixer
            .sends
            .iter()
            .filter(|send| send.track_id == track.track.id)
        {
            let Some(bus) = ids.buses.get(&send.return_bus_id) else {
                return Err(ExportError::new(format!(
                    "track \"{}\" sends to an undefined bus",
                    track.track.name
                )));
            };
            let value = if send.position == SendPosition::PostFader && send.enabled {
                json!(send.level_db)
            } else {
                json!({
                    "level_db": send.level_db,
                    "position": if send.position == SendPosition::PreFader { "pre" } else { "post" },
                    "enabled": send.enabled,
                })
            };
            sends.insert(bus.clone(), value);
        }
        if !sends.is_empty() {
            declaration.insert("sends".into(), Value::Object(sends));
        }
        if let TrackRole::Kit(_) = track.role {
            let (gain, pan) = pan_law(track.track.pan_law, track.track.gain_db, track.track.pan);
            declaration.insert("gain_db".into(), json!(gain));
            declaration.insert("pan".into(), json!(pan));
        }
        if !declaration.is_empty() {
            tracks.insert(track.id.clone(), Value::Object(declaration));
        }
    }
    if !tracks.is_empty() {
        mix.insert("tracks".into(), Value::Object(tracks));
    }
    if !buses.is_empty() {
        mix.insert("buses".into(), Value::Object(buses));
    }
    let sidechain = sidechain(export, ids);
    if !sidechain.is_empty() {
        mix.insert("sidechain".into(), Value::Array(sidechain));
    }
    let mut master = Map::new();
    if export.session.settings.master_db != 0.0 {
        master.insert("gain_db".into(), json!(export.session.settings.master_db));
    }
    let master_effects = effects(
        export,
        ids,
        "master",
        &export.session.arrangement.mixer.master_effects,
    )?;
    if !master_effects.is_empty() {
        master.insert("effects".into(), Value::Array(master_effects));
    }
    if !master.is_empty() {
        mix.insert("master".into(), Value::Object(master));
    }
    let automation = automation(export, ids);
    if !automation.is_empty() {
        mix.insert("automation".into(), Value::Object(automation));
    }
    if !mix.is_empty() {
        document.insert("mix".into(), Value::Object(mix));
    }
    Ok(())
}

/// Builds the sidechain routes declared by the canonical mixer.
fn sidechain(export: &mut Export<'_>, ids: &MixIds) -> Vec<Value> {
    let mut result = Vec::new();
    let mut seen = BTreeSet::new();
    for send in &export.session.arrangement.mixer.sidechain_sends {
        let (Some(from), Some((owner, effect))) = (
            track_score_id(export, &send.source_track_id),
            ids.effects.get(&send.target_device_id),
        ) else {
            omit(
                &mut export.omissions,
                "sidechain",
                format!(
                    "the route from \"{}\" targets a device the Score does not export",
                    send.source_track_id
                ),
            );
            continue;
        };
        let key = (from.clone(), owner.clone(), effect.clone());
        if !seen.insert(key) {
            continue;
        }
        let mut route = json!({
            "from": from,
            "to": effect_target(owner, effect),
        });
        if send.level_db != 0.0 {
            route["level_db"] = json!(send.level_db);
        }
        if send.position == SendPosition::PreFader {
            route["position"] = json!("pre");
        }
        if !send.enabled {
            route["enabled"] = json!(false);
        }
        result.push(route);
    }
    result.sort_by_key(|route| {
        (
            route["from"].as_str().unwrap_or_default().to_owned(),
            route["to"]["effect"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
        )
    });
    result
}

/// The Score owner of an effect device.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum ReferenceOwner {
    Instrument(String),
    Kit(String),
    Bus(String),
    Master,
}

/// Renders the Score reference to one effect device.
fn effect_target(owner: &ReferenceOwner, effect: &str) -> Value {
    let mut to = json!({"effect": effect});
    match owner {
        ReferenceOwner::Instrument(id) => to["instrument"] = json!(id),
        ReferenceOwner::Kit(id) => to["kit"] = json!(id),
        ReferenceOwner::Bus(id) => to["bus"] = json!(id),
        ReferenceOwner::Master => to["master"] = json!(true),
    }
    to
}

/// Longest text of one curve before it continues in the next list item.
const CURVE_LIMIT: usize = 96;

/// Builds the automation declarations from canonical lanes.
fn automation(export: &mut Export<'_>, ids: &MixIds) -> Map<String, Value> {
    let mut tracks = BTreeMap::<String, BTreeMap<String, Value>>::new();
    let mut buses = BTreeMap::<String, BTreeMap<String, Value>>::new();
    let mut master = BTreeMap::<String, Value>::new();
    let session = export.session;
    for lane in &session.arrangement.automation_lanes {
        let subject = format!("automation \"{}\"", lane.id);
        let (owner, key) = match automation_target(export, ids, &lane.target) {
            Ok(target) => target,
            Err(reason) => {
                omit(&mut export.omissions, subject, reason);
                continue;
            }
        };
        let targets = match owner {
            ReferenceOwner::Instrument(id) | ReferenceOwner::Kit(id) => {
                tracks.entry(id).or_default()
            }
            ReferenceOwner::Bus(id) => buses.entry(id).or_default(),
            ReferenceOwner::Master => &mut master,
        };
        if targets.contains_key(&key) {
            omit(
                &mut export.omissions,
                subject,
                "another lane already controls the same Score target",
            );
            continue;
        }
        if matches!(
            lane.interpolation,
            AutomationInterpolation::LinearAmplitude { .. }
        ) {
            omit(
                &mut export.omissions,
                &subject,
                "the Score evaluates this volume automation linearly",
            );
        }
        let (offset, pan) = automation_offset(export, &lane.target);
        if pan {
            omit(
                &mut export.omissions,
                subject,
                "pan automation on a non-linear pan law cannot be converted",
            );
            continue;
        }
        let parameter = match &lane.target {
            AutomationTarget::DeviceParameter {
                device_id,
                parameter_id,
            } => internal_parameter(export, device_id, parameter_id),
            _ => None,
        };
        let switches = lane.interpolation == AutomationInterpolation::Step
            || parameter.is_some_and(|parameter| parameter.unit.is_discrete());
        let end = export.sections.last().map_or(0, |section| section.end_tick);
        let (points, left_out) = points_before(lane, &session.arrangement.timebase, end, switches);
        if left_out {
            omit(
                &mut export.omissions,
                subject,
                "the point at the end of the song is left out",
            );
        }
        let points = points
            .into_iter()
            .map(|(tick, value)| {
                let value = parameter.map_or_else(
                    || json!(rounded(value + offset)),
                    |parameter| param_value_json(&parameter.from_normalized(value)),
                );
                (tick, value)
            })
            .collect::<Vec<_>>();
        let points = curve_points(&points, switches);
        if !points.is_empty() {
            targets.insert(key, section_curves(&export.sections, export.ppq, &points));
        }
    }
    let mut automation = Map::new();
    for (group, owners) in [("tracks", tracks), ("buses", buses)] {
        let owners = owners
            .into_iter()
            .filter(|(_, targets)| !targets.is_empty())
            .map(|(id, targets)| (id, targets.into_iter().collect()))
            .collect::<Map<_, _>>();
        if !owners.is_empty() {
            automation.insert(group.into(), Value::Object(owners));
        }
    }
    if !master.is_empty() {
        automation.insert("master".into(), master.into_iter().collect());
    }
    automation
}

/// Returns the points that give a lane its values before `end`, and whether a
/// point is left out. The song ends no earlier than the last point of a lane, so
/// only a point at `end` itself has no place in the Score.
fn points_before(
    lane: &riffra_core::AutomationLane,
    timebase: &riffra_core::ProjectTimebase,
    end: u64,
    switches: bool,
) -> (Vec<(u64, f64)>, bool) {
    let mut points = lane
        .points
        .iter()
        .map(|point| (point.tick.0, point.value))
        .collect::<Vec<_>>();
    let Some((_, target)) = points.pop_if(|(tick, _)| *tick >= end) else {
        return (points, false);
    };
    match points.last() {
        // The first point also sets the value before it.
        None => points.push((0, target)),
        Some(&(tick, value))
            if !switches && lane.interpolation == AutomationInterpolation::Linear =>
        {
            if tick + 1 < end {
                let seconds = |tick| timebase.ticks_to_seconds(tick);
                let ratio = (seconds(end - 1) - seconds(tick)) / (seconds(end) - seconds(tick));
                points.push((end - 1, value + (target - value) * ratio));
            }
        }
        Some(_) => return (points, true),
    }
    (points, false)
}

/// One written point; `ramp` moves to it in a straight line.
struct CurvePoint {
    tick: u64,
    value: Value,
    ramp: bool,
}

/// Selects the points that reproduce a lane and how each is reached.
fn curve_points(points: &[(u64, Value)], switches: bool) -> Vec<CurvePoint> {
    let mut result = Vec::new();
    for (index, (tick, value)) in points.iter().enumerate() {
        let previous = index.checked_sub(1).map(|index| &points[index]);
        let continues = previous.is_some_and(|(_, previous)| previous == value);
        // A held value on the tick before a switch is implied by the switch.
        let implied = |(next_tick, next_value): &(u64, Value)| {
            next_value == value || (!switches && *next_tick == tick + 1)
        };
        if continues && points.get(index + 1).is_some_and(implied) {
            continue;
        }
        result.push(CurvePoint {
            tick: *tick,
            value: value.clone(),
            ramp: !switches
                && !continues
                && previous.is_some_and(|(previous, _)| previous + 1 < *tick),
        });
    }
    result
}

/// Writes the points of one lane under the sections they fall in.
fn section_curves(sections: &[SongSection], ppq: u32, points: &[CurvePoint]) -> Value {
    let mut occurrences = Vec::<(&str, Vec<Option<Value>>)>::new();
    for section in sections {
        let start = points.partition_point(|point| point.tick < section.start_tick);
        let end = points.partition_point(|point| point.tick < section.end_tick);
        let curve = (start < end).then(|| curve(section, ppq, &points[start..end]));
        match occurrences
            .iter_mut()
            .find(|(name, _)| *name == section.name)
        {
            Some((_, curves)) => curves.push(curve),
            None => occurrences.push((&section.name, vec![curve])),
        }
    }
    let mut result = Map::new();
    for (name, curves) in occurrences {
        if curves.iter().all(|curve| *curve == curves[0]) {
            if let Some(curve) = &curves[0] {
                result.insert(name.to_owned(), curve.clone());
            }
            continue;
        }
        for (index, curve) in curves.into_iter().enumerate() {
            if let Some(curve) = curve {
                result.insert(format!("{name}#{}", index + 1), curve);
            }
        }
    }
    Value::Object(result)
}

/// Writes the points of one section occurrence as a value or a curve.
fn curve(section: &SongSection, ppq: u32, points: &[CurvePoint]) -> Value {
    if let [point] = points
        && point.tick == section.start_tick
        && !point.ramp
        && !point.value.is_string()
    {
        return point.value.clone();
    }
    let mut lines = vec![String::new()];
    for point in points {
        let at = section.position(point.tick, ppq);
        let bar = &at["bar"];
        let position = match (&at["step"], at["offset_quarters"].as_str()) {
            (_, Some(quarters)) => format!("{bar}+{quarters}"),
            (step, None) if *step == json!(1) => bar.to_string(),
            (step, None) => format!("{bar}.{step}"),
        };
        let value = point
            .value
            .as_f64()
            .map_or_else(|| point.value.to_string(), |number| number.to_string());
        let token = format!("{}{position}={value}", if point.ramp { "->" } else { "" });
        let line = lines.last_mut().expect("one line exists");
        if line.is_empty() {
            *line = token;
        } else if line.len() + 1 + token.len() <= CURVE_LIMIT {
            line.push(' ');
            line.push_str(&token);
        } else {
            lines.push(token);
        }
    }
    if lines.len() == 1 {
        return lines.remove(0).into();
    }
    lines.into()
}

/// Returns the pan law gain offset applied to a lane and whether it controls pan.
fn automation_offset(export: &Export<'_>, target: &AutomationTarget) -> (f64, bool) {
    let converted = |pan: PanLaw, gain: f64, pan_value: f64| pan_law(pan, gain, pan_value);
    match target {
        AutomationTarget::TrackMix {
            track_id,
            parameter,
        } => {
            let Some(track) = export
                .session
                .arrangement
                .tracks
                .iter()
                .find(|track| track.id == *track_id)
            else {
                return (0.0, false);
            };
            match parameter {
                TrackMixParameter::Volume => {
                    let (gain, _) = converted(track.pan_law, track.gain_db, track.pan);
                    (gain - track.gain_db, false)
                }
                TrackMixParameter::Pan => (0.0, track.pan_law != PanLaw::LinearBalance),
            }
        }
        AutomationTarget::BusMix { bus_id, parameter } => {
            let Some(bus) = export
                .session
                .arrangement
                .mixer
                .buses
                .iter()
                .find(|bus| bus.id == *bus_id)
            else {
                return (0.0, false);
            };
            match parameter {
                BusMixParameter::Gain => {
                    let (gain, _) = converted(bus.pan_law, bus.gain_db, bus.pan);
                    (gain - bus.gain_db, false)
                }
                BusMixParameter::Pan => (0.0, bus.pan_law != PanLaw::LinearBalance),
            }
        }
        _ => (0.0, false),
    }
}

/// Maps one canonical lane target to its Score owner and key, or explains why
/// the Score cannot express it.
fn automation_target(
    export: &mut Export<'_>,
    ids: &MixIds,
    target: &AutomationTarget,
) -> Result<(ReferenceOwner, String), String> {
    let mixer = &export.session.arrangement.mixer;
    match target {
        AutomationTarget::TrackMix {
            track_id,
            parameter,
        } => {
            let id = track_score_id(export, track_id).ok_or("the track is not exported")?;
            let key = match parameter {
                TrackMixParameter::Volume => "volume",
                TrackMixParameter::Pan => "pan",
            };
            Ok((ReferenceOwner::Instrument(id), key.into()))
        }
        AutomationTarget::BusMix { bus_id, parameter } => {
            let id = ids.buses.get(bus_id).ok_or("the bus is not exported")?;
            let key = match parameter {
                BusMixParameter::Gain => "gain",
                BusMixParameter::Pan => "pan",
            };
            Ok((ReferenceOwner::Bus(id.clone()), key.into()))
        }
        AutomationTarget::MasterGain => Ok((ReferenceOwner::Master, "gain".into())),
        AutomationTarget::SendLevel { send_id } => {
            let send = mixer
                .sends
                .iter()
                .find(|send| send.id == *send_id)
                .ok_or("the send is not exported")?;
            let track = track_score_id(export, &send.track_id);
            let (Some(track), Some(bus)) = (track, ids.buses.get(&send.return_bus_id)) else {
                return Err("the send source or bus is not exported".into());
            };
            Ok((ReferenceOwner::Instrument(track), format!("send:{bus}")))
        }
        AutomationTarget::SidechainSendLevel { sidechain_send_id } => {
            let send = mixer
                .sidechain_sends
                .iter()
                .find(|send| send.id == *sidechain_send_id)
                .ok_or("the sidechain route is not exported")?;
            let from = track_score_id(export, &send.source_track_id);
            let (Some(from), Some((owner, effect))) =
                (from, ids.effects.get(&send.target_device_id))
            else {
                return Err(
                    "the sidechain route targets a device the Score does not export".into(),
                );
            };
            Ok((owner.clone(), format!("sidechain:{effect}:{from}")))
        }
        AutomationTarget::DeviceParameter {
            device_id,
            parameter_id,
        } => {
            let name = if internal_parameter(export, device_id, parameter_id).is_some() {
                parameter_id.clone()
            } else {
                parameter_name(export, device_id, parameter_id)?
                    .ok_or("the plugin parameter name is not available")?
            };
            if let Some((owner, effect)) = ids.effects.get(device_id) {
                return Ok((owner.clone(), format!("{effect}.{name}")));
            }
            let (track, instrument) = export
                .session
                .arrangement
                .tracks
                .iter()
                .filter_map(|track| Some((track, track.instrument.as_ref()?)))
                .find(|(_, instrument)| instrument.id == *device_id)
                .ok_or("the target device is not exported")?;
            if instrument.as_vst3().is_none() {
                return Err(
                    "built-in instrument parameters are written as performance events, not mix automation"
                        .into(),
                );
            }
            if super::kit_of(export, &track.id).is_some() {
                return Err(
                    "kit source parameters cannot be targeted by Score mix automation".into(),
                );
            }
            let id = track_score_id(export, &track.id).ok_or("the instrument is not exported")?;
            Ok((ReferenceOwner::Instrument(id), format!("source:{name}")))
        }
    }
}

/// Resolves a native effect parameter from the catalog.
fn internal_parameter(
    export: &Export<'_>,
    device_id: &DeviceId,
    parameter_id: &str,
) -> Option<&'static InternalParameterSpec> {
    let internal = export
        .session
        .arrangement
        .effect_device(device_id)?
        .as_internal()?;
    riffra_core::InternalEffectCatalog::spec(internal.effect_type).parameter(parameter_id)
}

/// Resolves a stable plugin parameter ID to its Score selector.
fn parameter_name(
    export: &mut Export<'_>,
    device_id: &DeviceId,
    parameter_id: &str,
) -> Result<Option<String>, String> {
    let plugin = export
        .session
        .arrangement
        .tracks
        .iter()
        .flat_map(|track| {
            track
                .instrument
                .as_ref()
                .and_then(|instrument| {
                    instrument
                        .as_vst3()
                        .map(|plugin| (instrument.id.clone(), plugin))
                })
                .into_iter()
                .chain(
                    track
                        .effects
                        .iter()
                        .filter_map(|effect| Some((effect.id.clone(), effect.as_vst3()?))),
                )
        })
        .chain(
            export
                .session
                .arrangement
                .mixer
                .buses
                .iter()
                .flat_map(|bus| {
                    bus.effects
                        .iter()
                        .filter_map(|effect| Some((effect.id.clone(), effect.as_vst3()?)))
                }),
        )
        .chain(
            export
                .session
                .arrangement
                .mixer
                .master_effects
                .iter()
                .filter_map(|effect| Some((effect.id.clone(), effect.as_vst3()?))),
        )
        .find(|(id, _)| id == device_id);
    let Some((_, plugin)) = plugin else {
        return Err("the automation target is not a VST3 plugin".into());
    };
    let parameters = if let Some(cached) = export.parameters.get(device_id) {
        cached
            .iter()
            .map(|parameter| {
                (
                    parameter.id.clone(),
                    parameter.name.clone(),
                    parameter.index,
                )
            })
            .collect::<Vec<_>>()
    } else {
        let described =
            riffra_catalog::plugins::validation::describe_parameters(export.scanner, plugin, &[])
                .map_err(|error| format!("plugin parameters could not be read: {error}"))?;
        let parameters = described
            .parameters
            .iter()
            .map(|parameter| {
                (
                    parameter.parameter_id.clone(),
                    parameter.name.clone(),
                    parameter.index,
                )
            })
            .collect::<Vec<_>>();
        export.parameters.insert(
            device_id.clone(),
            described
                .parameters
                .iter()
                .map(|parameter| super::PluginParameter {
                    id: parameter.parameter_id.clone(),
                    name: parameter.name.clone(),
                    index: parameter.index,
                })
                .collect(),
        );
        parameters
    };
    let Some((_, name, index)) = parameters
        .iter()
        .find(|(id, _, _)| id.as_deref() == Some(parameter_id))
    else {
        return Ok(None);
    };
    let duplicates = parameters
        .iter()
        .filter(|(_, other, _)| other == name)
        .count();
    Ok(Some(if duplicates > 1 {
        format!("{name}#{index}")
    } else {
        name.clone()
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use riffra_core::{CreativeSession, Track, TrackInstrument};

    fn test_db() -> &'static riffra_host::LibraryDb {
        static DB: std::sync::OnceLock<riffra_host::LibraryDb> = std::sync::OnceLock::new();
        DB.get_or_init(|| {
            let root = std::env::temp_dir().join(format!(
                "riffra-score-production-db-{}",
                uuid::Uuid::now_v7()
            ));
            riffra_host::LibraryDb::open(&root).unwrap()
        })
    }

    fn export<'a>(
        session: &'a CreativeSession,
        sections: Vec<super::super::SongSection>,
        tracks: Vec<super::super::ExportTrack<'a>>,
    ) -> Export<'a> {
        Export {
            session,
            db: test_db(),
            data_root: std::path::Path::new("."),
            catalog: crate::test_support::empty_built_in_catalog(),
            scanner: std::path::Path::new("unused"),
            ppq: 480,
            sections,
            tracks,
            kits: BTreeMap::new(),
            original: None,
            omissions: Vec::new(),
            files: BTreeMap::new(),
            audio_files: BTreeMap::new(),
            parameters: BTreeMap::new(),
            written_articulations: BTreeMap::new(),
        }
    }

    #[test]
    fn plugin_automation_targets_the_source_or_the_effect() {
        let mut session = CreativeSession::new(1);
        let mut track = Track::instrument("track:1".try_into().unwrap(), "Lead".into());
        track.instrument = Some(
            TrackInstrument::vst3(
                "device:instrument".try_into().unwrap(),
                "Synth".into(),
                "C:/plugins/synth.vst3".into(),
            )
            .unwrap(),
        );
        track.effects.push(
            EffectDevice::new(
                "device:effect".try_into().unwrap(),
                "Drive".into(),
                "C:/plugins/drive.vst3".into(),
            )
            .unwrap(),
        );
        session.arrangement.tracks.push(track);
        let section = super::super::SongSection {
            base: "verse".into(),
            name: "verse".into(),
            start_tick: 0,
            end_tick: 1920,
            bar_lengths: vec![1920],
            bar_starts: vec![0],
            meter: (4, 4),
            bpm: 120.0,
            tonic: "C".into(),
            scale: None,
            inherited: false,
        };
        let tracks = vec![super::super::ExportTrack {
            id: "lead".into(),
            track: &session.arrangement.tracks[0],
            role: TrackRole::Instrument,
        }];
        let mut export = export(&session, vec![section], tracks);
        export.parameters.insert(
            "device:instrument".try_into().unwrap(),
            vec![super::super::PluginParameter {
                id: Some("cutoff".into()),
                name: "Cutoff".into(),
                index: 0,
            }],
        );
        export.parameters.insert(
            "device:effect".try_into().unwrap(),
            vec![super::super::PluginParameter {
                id: Some("drive".into()),
                name: "Drive".into(),
                index: 0,
            }],
        );
        let ids = MixIds::new(&export);
        assert_eq!(
            automation_target(
                &mut export,
                &ids,
                &AutomationTarget::DeviceParameter {
                    device_id: "device:instrument".try_into().unwrap(),
                    parameter_id: "cutoff".into(),
                },
            ),
            Ok((
                ReferenceOwner::Instrument("lead".into()),
                "source:Cutoff".into()
            ))
        );
        assert_eq!(
            automation_target(
                &mut export,
                &ids,
                &AutomationTarget::DeviceParameter {
                    device_id: "device:effect".try_into().unwrap(),
                    parameter_id: "drive".into(),
                },
            ),
            Ok((
                ReferenceOwner::Instrument("lead".into()),
                "drive.Drive".into()
            ))
        );
    }
}
