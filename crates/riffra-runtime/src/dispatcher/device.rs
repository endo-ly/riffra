//! Instrument slot, effect, and missing-dependency commands.

use super::{DispatchError, HostDispatcher, parse_asset_id};
use riffra_api::ControlOutput;
use riffra_api::output::{
    DeviceCapabilities, DeviceInspection, DeviceParameterChoice, DeviceParameterInfo,
    DeviceSidechainCapability, PluginRole,
};
use riffra_api::params::{
    EffectAddParams, InternalEffectSetParams, MissingPluginReplaceParams, MissingRelinkParams,
    NativeEffectAddSpec, PluginPathParams, PluginStateImportParams,
};
use riffra_catalog::plugins;
use riffra_core::application::{CreatedEntityIds, CreatedEntityKind};
use riffra_core::{
    Arrangement, AssetKind, DeviceId, DeviceRef, EffectDevice, EffectOwner, InternalEffect,
    InternalEffectCatalog, InternalParamValue, InternalParameterSpec, ParameterUnit,
};
use std::path::{Path, PathBuf};

/// Resolves the native effect a device identifies from canonical state alone.
///
/// Returns `None` for a VST3 effect or a built-in instrument so that callers
/// fall back to the audio runtime.
///
/// # Errors
///
/// Returns a description when the owner or device is not registered.
pub(crate) fn internal_effect_device<'a>(
    arrangement: &'a Arrangement,
    owner: &EffectOwner,
    device_id: &DeviceId,
) -> Result<Option<(&'a EffectDevice, &'a InternalEffect)>, String> {
    match arrangement
        .device(owner, device_id)
        .map_err(|error| error.to_string())?
    {
        DeviceRef::Effect(device) => Ok(device.as_internal().map(|effect| (device, effect))),
        DeviceRef::Instrument(_) => Ok(None),
    }
}

/// Builds the parameter list of one native effect from the catalog.
pub(crate) fn internal_effect_parameters(effect: &InternalEffect) -> Vec<DeviceParameterInfo> {
    InternalEffectCatalog::spec(effect.effect_type)
        .parameters
        .iter()
        .enumerate()
        .map(|(index, parameter)| {
            let value = effect
                .params
                .get(&parameter.id)
                .unwrap_or(&parameter.default);
            internal_parameter_info(index, parameter, value)
        })
        .collect()
}

/// Returns the catalog parameter at one normalized parameter index.
///
/// # Errors
///
/// Returns a description when the index is outside the effect catalog.
pub(crate) fn internal_parameter_at(
    effect: &InternalEffect,
    index: u32,
) -> Result<&'static InternalParameterSpec, String> {
    InternalEffectCatalog::spec(effect.effect_type)
        .parameters
        .get(index as usize)
        .ok_or_else(|| format!("native effect parameter is not registered: {index}"))
}

/// Formats one normalized native parameter value as its display text.
///
/// # Errors
///
/// Returns a description when the index is outside the effect catalog.
pub(crate) fn internal_parameter_display(
    effect: &InternalEffect,
    index: u32,
    value: f32,
) -> Result<String, String> {
    let parameter = internal_parameter_at(effect, index)?;
    Ok(display_value(
        parameter,
        &parameter.from_normalized(f64::from(value)),
    ))
}

/// Builds the inspection of one native effect from canonical state.
pub(crate) fn internal_effect_inspection(
    device: &EffectDevice,
    effect: &InternalEffect,
) -> DeviceInspection {
    let spec = InternalEffectCatalog::spec(effect.effect_type);
    DeviceInspection {
        id: device.id.clone(),
        name: device.name.clone(),
        source: "native".into(),
        bypassed: device.bypassed,
        capabilities: DeviceCapabilities {
            parameters: true,
            state: false,
            presets: false,
            editor: false,
            sidechain: DeviceSidechainCapability {
                available: spec.supports_sidechain,
                mono: spec.supports_sidechain,
                stereo: spec.supports_sidechain,
                channels: if spec.supports_sidechain { 2 } else { 0 },
                reason: (!spec.supports_sidechain)
                    .then(|| "the native effect has no auxiliary input".into()),
            },
        },
        parameter_count: spec.parameters.len(),
        state_persisted: false,
    }
}

fn internal_parameter_info(
    index: usize,
    parameter: &InternalParameterSpec,
    value: &InternalParamValue,
) -> DeviceParameterInfo {
    let normalized = parameter
        .to_normalized(value)
        .expect("canonical parameter value was validated against the catalog");
    let default = parameter
        .to_normalized(&parameter.default)
        .expect("catalog default parameter value is valid");
    let discrete = parameter.unit.is_discrete();
    let choices = match parameter.unit {
        ParameterUnit::Discrete => parameter
            .choices
            .iter()
            .enumerate()
            .map(|(choice, label)| DeviceParameterChoice {
                value: choice as f32 / (parameter.choices.len().saturating_sub(1)) as f32,
                display_value: (*label).to_owned(),
            })
            .collect(),
        ParameterUnit::Bool => vec![
            DeviceParameterChoice {
                value: 0.0,
                display_value: "Off".to_owned(),
            },
            DeviceParameterChoice {
                value: 1.0,
                display_value: "On".to_owned(),
            },
        ],
        _ => Vec::new(),
    };
    DeviceParameterInfo {
        parameter_id: Some(parameter.id.clone()),
        index: index as u32,
        name: Some(parameter.name.clone()),
        value: normalized as f32,
        default_value: default as f32,
        automatable: parameter.automatable,
        display_value: display_value(parameter, value),
        label: unit_label(parameter.unit).to_owned(),
        discrete,
        step_count: match parameter.unit {
            ParameterUnit::Discrete => parameter.choices.len() as u32,
            ParameterUnit::Bool => 2,
            _ => 0,
        },
        choices,
        native_value: Some(value.clone()),
        unit: Some(parameter.unit),
        min: (!discrete).then_some(parameter.minimum),
        max: (!discrete).then_some(parameter.maximum),
    }
}

fn unit_label(unit: ParameterUnit) -> &'static str {
    match unit {
        ParameterUnit::Hz => "Hz",
        ParameterUnit::Db => "dB",
        ParameterUnit::Ms => "ms",
        ParameterUnit::Percent => "%",
        ParameterUnit::Ratio => ":1",
        ParameterUnit::Bits => "bit",
        ParameterUnit::Degrees => "°",
        ParameterUnit::Q | ParameterUnit::Discrete | ParameterUnit::Bool => "",
    }
}

fn display_value(parameter: &InternalParameterSpec, value: &InternalParamValue) -> String {
    match value {
        InternalParamValue::Bool(true) => "On".into(),
        InternalParamValue::Bool(false) => "Off".into(),
        InternalParamValue::Choice(label) => label.clone(),
        InternalParamValue::Number(number) => {
            let label = unit_label(parameter.unit);
            let number = format_number(*number);
            match label {
                "" => number,
                "%" | ":1" | "°" => format!("{number}{label}"),
                label => format!("{number} {label}"),
            }
        }
    }
}

/// Formats a physical value with at most two decimals and no trailing zeros.
fn format_number(value: f64) -> String {
    let text = format!("{value:.2}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text == "-0" {
        "0".into()
    } else {
        text.to_owned()
    }
}

impl HostDispatcher<'_> {
    pub(super) fn import_plugin_state<S: riffra_core::ProjectStorage + ?Sized>(
        &self,
        application: &mut riffra_core::application::Application<'_, S>,
        params: PluginStateImportParams,
    ) -> Result<ControlOutput, DispatchError> {
        let canonical = application.canonical_state();
        let arrangement = &canonical.session.arrangement;
        let device_id = match params.device_id.as_ref() {
            Some(id) => id,
            None => {
                let riffra_core::EffectOwner::Track { id } = &params.owner else {
                    return Err(DispatchError::invalid_request(
                        "deviceId is required for a Bus or Master effect",
                    ));
                };
                &arrangement
                    .tracks
                    .iter()
                    .find(|track| &track.id == id)
                    .and_then(|track| track.instrument.as_ref())
                    .ok_or("track has no instrument")?
                    .id
            }
        };
        let device = arrangement
            .device(&params.owner, device_id)
            .map_err(|error| DispatchError::CommandFailed(error.to_string()))?;
        let plugin = device.plugin().ok_or_else(|| {
            if device.internal_effect().is_some() {
                DispatchError::invalid_request("native effects do not expose VST3 plugin state")
            } else {
                DispatchError::invalid_request(
                    "built-in instruments do not expose VST3 plugin state",
                )
            }
        })?;
        let catalog_plugin = plugins::validated_entry_at_path(&self.data_root, &plugin.path)
            .map_err(DispatchError::CommandFailed)?;
        plugins::validate_plugin_state(&params.state, &catalog_plugin).map_err(
            |error| match error {
                plugins::PluginStateError::DifferentPlugin => {
                    DispatchError::CommandFailed(error.to_string())
                }
                _ => DispatchError::invalid_request(error.to_string()),
            },
        )?;
        self.edited(
            application.replace_plugin_state(
                &params.owner,
                device_id,
                params.state.parameter_values,
                params.state.state_data,
                device.bypassed(),
            )?,
            application,
        )
    }

    pub(super) fn set_vst3_instrument<S: riffra_core::ProjectStorage + ?Sized>(
        &self,
        application: &mut riffra_core::application::Application<'_, S>,
        params: PluginPathParams,
    ) -> Result<ControlOutput, DispatchError> {
        let (name, plugin_path, plugin_identifier) = self.plugin_for_slot(
            params.plugin_path.as_deref(),
            params.plugin_id.as_deref(),
            PluginRole::Instrument,
        )?;
        let snapshot = application.canonical_state();
        let track = snapshot
            .session
            .arrangement
            .tracks
            .iter()
            .find(|track| track.id == params.track_id)
            .ok_or_else(|| format!("track is not registered: {}", params.track_id))?;
        let id = match track.instrument.as_ref() {
            Some(instrument) => instrument.id.clone(),
            None => DeviceId::new(format!("device:instrument:{}", params.track_id))
                .map_err(|error| DispatchError::CommandFailed(error.to_string()))?,
        };
        let creates_device = track.instrument.is_none();
        let instrument = riffra_core::TrackInstrument::vst3_with_identifier(
            id.clone(),
            name,
            plugin_path.to_string_lossy().into_owned(),
            plugin_identifier,
        )
        .map_err(DispatchError::CommandFailed)?;
        application.set_track_instrument(&track.id, Some(instrument))?;
        self.arrangement_mutation(
            if creates_device {
                CreatedEntityIds::from([(CreatedEntityKind::Devices, vec![id.to_string()])])
            } else {
                Default::default()
            },
            application,
        )
    }

    pub(super) fn add_effect<S: riffra_core::ProjectStorage + ?Sized>(
        &self,
        application: &mut riffra_core::application::Application<'_, S>,
        params: EffectAddParams,
    ) -> Result<ControlOutput, DispatchError> {
        if let Some(native) = params.native {
            if params.plugin_path.is_some() || params.plugin_id.is_some() {
                return Err(DispatchError::invalid_request(
                    "select exactly one of native, pluginPath, or pluginId",
                ));
            }
            return self.add_internal_effect(application, &params.owner, native);
        }
        let (name, plugin_path, plugin_identifier) = self.plugin_for_slot(
            params.plugin_path.as_deref(),
            params.plugin_id.as_deref(),
            PluginRole::Effect,
        )?;
        self.created(
            application.add_effect_with_created_ids(
                &params.owner,
                name,
                plugin_path.to_string_lossy().into_owned(),
                plugin_identifier,
            )?,
            application,
        )
    }

    fn add_internal_effect<S: riffra_core::ProjectStorage + ?Sized>(
        &self,
        application: &mut riffra_core::application::Application<'_, S>,
        owner: &riffra_core::EffectOwner,
        spec: NativeEffectAddSpec,
    ) -> Result<ControlOutput, DispatchError> {
        let (name, effect) = spec.into_effect();
        self.created(
            application.add_internal_effect_with_created_ids(owner, name, effect)?,
            application,
        )
    }

    pub(super) fn set_internal_effect<S: riffra_core::ProjectStorage + ?Sized>(
        &self,
        application: &mut riffra_core::application::Application<'_, S>,
        params: InternalEffectSetParams,
    ) -> Result<ControlOutput, DispatchError> {
        self.edited(
            application.set_internal_effect(
                &params.owner,
                &params.device_id,
                params.effect_type,
                params.params,
            )?,
            application,
        )
    }

    pub(super) fn relink_missing<S: riffra_core::ProjectStorage + ?Sized>(
        &self,
        application: &mut riffra_core::application::Application<'_, S>,
        params: MissingRelinkParams,
    ) -> Result<ControlOutput, DispatchError> {
        let old_id = parse_asset_id(&params.asset_id)?;
        let path = Path::new(&params.new_path);
        if !path.is_file() {
            return Err(DispatchError::CommandFailed(format!(
                "replacement asset does not exist: {}",
                path.display()
            )));
        }
        let name = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .filter(|name| !name.is_empty())
            .unwrap_or("audio");
        let new_id = riffra_host::register(
            self.library(),
            AssetKind::Audio,
            name,
            &path.to_string_lossy(),
            Some(riffra_core::Provenance::imported()),
        )?;
        self.edited(
            application.replace_asset_references(&old_id, new_id)?,
            application,
        )
    }

    pub(super) fn replace_missing_plugin<S: riffra_core::ProjectStorage + ?Sized>(
        &self,
        application: &mut riffra_core::application::Application<'_, S>,
        params: MissingPluginReplaceParams,
    ) -> Result<ControlOutput, DispatchError> {
        let path = Path::new(&params.new_path);
        if !path.exists() {
            return Err(DispatchError::CommandFailed(format!(
                "replacement VST3 path does not exist: {}",
                path.display()
            )));
        }
        let name = plugins::display_name(path);
        let snapshot = application.canonical_state();
        let is_instrument = snapshot.session.arrangement.tracks.iter().any(|track| {
            track
                .instrument
                .as_ref()
                .is_some_and(|instrument| instrument.id == params.device_id)
        });
        if is_instrument {
            let replacement = riffra_core::TrackInstrument::vst3(
                params.device_id.clone(),
                name,
                path.to_string_lossy().into_owned(),
            )
            .map_err(DispatchError::CommandFailed)?;
            return self.edited(
                application.replace_track_instrument(&params.device_id, replacement)?,
                application,
            );
        }
        let mut replacement = snapshot
            .session
            .arrangement
            .effect_device(&params.device_id)
            .cloned()
            .ok_or_else(|| format!("track device is not registered: {}", params.device_id))?;
        if replacement.as_internal().is_some() {
            return Err(DispatchError::invalid_request(
                "native effects do not reference a VST3 plugin",
            ));
        }
        replacement.name = name;
        let plugin = replacement
            .as_vst3_mut()
            .expect("a VST3 replacement was checked above");
        plugin.path = path.to_string_lossy().into_owned();
        plugin.plugin_identifier = None;
        plugin.disabled_placeholder = false;
        self.edited(
            application.replace_track_plugin(&params.device_id, replacement)?,
            application,
        )
    }

    fn plugin_for_slot(
        &self,
        path: Option<&str>,
        id: Option<&str>,
        expected_role: PluginRole,
    ) -> Result<(String, PathBuf, Option<String>), DispatchError> {
        if self.validate_plugin_roles {
            plugins::selected_plugin(&self.data_root, path, id, expected_role)
                .map_err(DispatchError::CommandFailed)
        } else {
            let path = plugins::selected_plugin_path(&self.data_root, path, id, expected_role)?;
            let identifier = plugins::catalog::plugin_identifier_if_unique(
                &self.data_root,
                &path.to_string_lossy(),
            );
            Ok((plugins::display_name(&path), path, identifier))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::internal_parameter_info;
    use crate::dispatcher::Dispatcher;
    use crate::test_support::{command as request, mutated_session};
    use riffra_api::output::{PluginEntry, PluginFormat, PluginRole, PluginScanState, ScanReport};
    use riffra_core::now_ms;
    use serde_json::json;
    use std::fs;

    fn catalog(root: &std::path::Path) {
        let report = ScanReport {
            root: root.to_string_lossy().into_owned(),
            started_at_ms: 0,
            finished_at_ms: 0,
            issues: Vec::new(),
            plugins: [
                (r"C:\Plugins\Synth.vst3", "synth-class"),
                (r"C:\Plugins\Reverb.vst3", "reverb-class"),
            ]
            .into_iter()
            .map(|(path, identifier)| PluginEntry {
                id: identifier.into(),
                name: path
                    .rsplit_once('\\')
                    .map_or(path, |(_, name)| name)
                    .trim_end_matches(".vst3")
                    .into(),
                vendor: None,
                version: None,
                identifier: Some(identifier.into()),
                format: PluginFormat::Vst3,
                role: Some(PluginRole::Instrument),
                path: path.into(),
                bundle: true,
                modified_at_ms: None,
                scan_state: PluginScanState::Validated,
                realtime_warm_up_seconds: None,
                plays_own_score: false,
            })
            .collect(),
        };
        riffra_catalog::plugins::catalog::save(root, &report).unwrap();
    }

    #[test]
    fn degree_parameters_format_without_a_gap() {
        // Arrange
        let spec =
            riffra_core::InternalEffectCatalog::spec(riffra_core::InternalEffectType::Phaser);
        let parameter = spec.parameter("stereo_phase_deg").unwrap();

        // Act
        let info = internal_parameter_info(0, parameter, &parameter.default);

        // Assert
        assert_eq!(info.label, "°");
        assert_eq!(info.display_value, "90°");
        assert_eq!(info.unit, Some(riffra_core::ParameterUnit::Degrees));
    }

    #[test]
    fn bit_parameters_format_with_a_gap() {
        // Arrange
        let spec =
            riffra_core::InternalEffectCatalog::spec(riffra_core::InternalEffectType::Bitcrusher);
        let parameter = spec.parameter("bits").unwrap();

        // Act
        let info = internal_parameter_info(0, parameter, &parameter.default);

        // Assert
        assert_eq!(info.label, "bit");
        assert_eq!(info.display_value, "16 bit");
        assert_eq!(info.unit, Some(riffra_core::ParameterUnit::Bits));
    }

    #[test]
    fn native_effect_parameters_are_applied_as_one_revision() {
        // Arrange
        let root = std::env::temp_dir().join(format!("riffra-dispatcher-native-{}", now_ms()));
        let dispatcher = Dispatcher::open(
            root.clone(),
            crate::test_support::prepare_built_in_resource_root(&root),
            root.clone(),
        )
        .unwrap();
        let track = dispatcher
            .dispatch(request("track.add", json!({"name":"Vocal","kind":"audio"})))
            .unwrap();
        let track_id = mutated_session(&track).arrangement.tracks[0].id.clone();
        let owner = json!({"kind":"track","id":track_id});
        let added = dispatcher
            .dispatch(request(
                "effect.add",
                json!({
                    "owner": owner,
                    "native": {"effectType": {"kind": "compressor", "mode": "clean"}},
                }),
            ))
            .unwrap();
        let added_session = mutated_session(&added);
        let device_id = added_session.arrangement.tracks[0].effects[0].id.clone();
        let revision = added_session.arrangement.revision;

        // Act
        let result = dispatcher.dispatch(request(
            "effect.native.set",
            json!({
                "owner": owner,
                "deviceId": device_id,
                "params": {"threshold_db": -24.0, "ratio": 4.0},
            }),
        ));
        let family_change = dispatcher.dispatch(request(
            "effect.native.set",
            json!({
                "owner": owner,
                "deviceId": device_id,
                "effectType": {"kind": "utility"},
                "params": {},
            }),
        ));

        // Assert
        let session = mutated_session(&result.unwrap());
        let effect = session.arrangement.tracks[0].effects[0]
            .as_internal()
            .unwrap();
        assert_eq!(
            effect.params["threshold_db"],
            riffra_core::InternalParamValue::Number(-24.0)
        );
        assert_eq!(
            effect.params["ratio"],
            riffra_core::InternalParamValue::Number(4.0)
        );
        assert_eq!(session.arrangement.revision, revision + 1);
        assert!(family_change.is_err());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn standalone_dispatcher_stores_plugin_paths_and_imports_state_by_identity() {
        let root = std::env::temp_dir().join(format!("riffra-dispatcher-plugins-{}", now_ms()));
        let dispatcher = Dispatcher::open(
            root.clone(),
            crate::test_support::prepare_built_in_resource_root(&root),
            root.clone(),
        )
        .unwrap();
        catalog(&root);
        let instrument_path = r"C:\Plugins\Synth.vst3";
        let effect_path = r"C:\Plugins\Reverb.vst3";
        let track = dispatcher
            .dispatch(request(
                "track.add",
                json!({"name":"Lead","kind":"instrument"}),
            ))
            .unwrap();
        let session = mutated_session(&track);
        let track_id = session.arrangement.tracks[0].id.clone();
        dispatcher
            .dispatch(request(
                "instrument.vst3.set",
                json!({"trackId":track_id,"pluginPath":instrument_path}),
            ))
            .unwrap();
        dispatcher
            .dispatch(request(
                "effect.add",
                json!({"owner":{"kind":"track","id":track_id},"pluginPath":effect_path}),
            ))
            .unwrap();

        let session = dispatcher.core.cell().read().canonical.clone().session;
        let track = &session.arrangement.tracks[0];
        let instrument = track.instrument.as_ref().unwrap();
        assert!(matches!(
            &instrument.source,
            riffra_core::TrackInstrumentSource::Vst3(plugin) if plugin.path == instrument_path
        ));
        assert_eq!(track.effects[0].as_vst3().unwrap().path, effect_path);

        let effect_id = track.effects[0].id.clone();
        let owner = json!({"kind":"track","id":track_id});
        dispatcher
            .dispatch(request(
                "device.bypass",
                json!({"owner":owner,"deviceId":effect_id,"bypassed":true}),
            ))
            .unwrap();
        let imported_result = dispatcher.dispatch(request("plugin.state.import", json!({"owner":owner,"deviceId":effect_id,"state":{
            "schemaVersion":2,"pluginIdentifier":"reverb-class","pluginPath":effect_path,"parameterValues":[0.75],"stateData":"c3RhdGU="
        }}))).unwrap();
        let imported_output = crate::test_support::output_value(&imported_result);
        assert!(!imported_output.to_string().contains("stateData"));
        assert!(
            imported_output["canonical"]["pluginStateHashes"][effect_id.as_str()]
                .as_str()
                .is_some_and(|hash| hash.len() == 16)
        );

        let imported = dispatcher.core.cell().read().canonical.clone().session;
        let effect = &imported.arrangement.tracks[0].effects[0];
        assert!(effect.bypassed);
        let plugin = effect.as_vst3().unwrap();
        assert_eq!(plugin.parameter_values, [0.75]);
        assert_eq!(plugin.state_data.as_deref(), Some("c3RhdGU="));

        let _ = fs::remove_dir_all(root);
    }
}
