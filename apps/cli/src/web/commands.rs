//! Control Command execution for the web gateway.

use super::AppState;
use axum::{
    Json,
    extract::{Request, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};
use riffra_api::params::SessionApplyParams;
use riffra_api::{CanonicalCommand, CommandScope, ControlCommand, ProjectCommand, RuntimeCommand};
use riffra_control::{ErrorCode, ProtocolError};
use serde::Deserialize;
use serde_json::Value;
use std::sync::Arc;

const MAX_COMMAND_BODY_BYTES: usize = 1024 * 1024;
const COMPUTER_ONLY_BODY: &str = r#"{"code":"forbidden","message":"this command is only available on the computer running Riffra","details":null}"#;

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct CommandRequest {
    command: String,
    params: Value,
    #[serde(default)]
    expected_project_id: Option<String>,
}

struct PreparedCommand {
    command: ControlCommand,
    expected_project_id: Option<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum WebAccess {
    Allowed,
    ComputerOnly,
}

#[derive(Debug)]
enum CommandRejection {
    ComputerOnly,
    Protocol(ProtocolError),
}

fn web_access(command: &ControlCommand) -> WebAccess {
    match command {
        ControlCommand::Canonical(command) => match command {
            CanonicalCommand::SessionGet(_)
            | CanonicalCommand::SessionInspect(_)
            | CanonicalCommand::SessionApply(_)
            | CanonicalCommand::SessionSettingsUpdate(_)
            | CanonicalCommand::HistoryList(_)
            | CanonicalCommand::HistoryDiff(_)
            | CanonicalCommand::Undo(_)
            | CanonicalCommand::Redo(_)
            | CanonicalCommand::HistoryRestore(_)
            | CanonicalCommand::MasterGainSet(_)
            | CanonicalCommand::MixerGet(_)
            | CanonicalCommand::MixBusList(_)
            | CanonicalCommand::MixBusAdd(_)
            | CanonicalCommand::MixBusUpdate(_)
            | CanonicalCommand::MixBusRemove(_)
            | CanonicalCommand::TrackOutputSet(_)
            | CanonicalCommand::SendList(_)
            | CanonicalCommand::SendAdd(_)
            | CanonicalCommand::SendUpdate(_)
            | CanonicalCommand::SendRemove(_)
            | CanonicalCommand::SidechainSendList(_)
            | CanonicalCommand::SidechainSendAdd(_)
            | CanonicalCommand::SidechainSendUpdate(_)
            | CanonicalCommand::SidechainSendRemove(_)
            | CanonicalCommand::TrackList(_)
            | CanonicalCommand::TrackAdd(_)
            | CanonicalCommand::TrackRemove(_)
            | CanonicalCommand::TrackDuplicate(_)
            | CanonicalCommand::TrackReorder(_)
            | CanonicalCommand::MarkerAdd(_)
            | CanonicalCommand::MarkerUpdate(_)
            | CanonicalCommand::MarkerRemove(_)
            | CanonicalCommand::TimebaseUpdate(_)
            | CanonicalCommand::TimebaseGetMap(_)
            | CanonicalCommand::MixdownGet(_)
            | CanonicalCommand::MixdownSet(_)
            | CanonicalCommand::InstrumentEventList(_)
            | CanonicalCommand::InstrumentEventAdd(_)
            | CanonicalCommand::InstrumentEventSet(_)
            | CanonicalCommand::InstrumentEventUpdate(_)
            | CanonicalCommand::InstrumentEventRemove(_)
            | CanonicalCommand::TimebaseSetMap(_)
            | CanonicalCommand::LoopRangeSet(_)
            | CanonicalCommand::PunchRangeSet(_)
            | CanonicalCommand::AutomationList(_)
            | CanonicalCommand::AutomationGet(_)
            | CanonicalCommand::AutomationEvaluate(_)
            | CanonicalCommand::AutomationSet(_)
            | CanonicalCommand::AutomationClear(_)
            | CanonicalCommand::AudioClipList(_)
            | CanonicalCommand::AudioClipAddAsset(_)
            | CanonicalCommand::AudioClipUpdate(_)
            | CanonicalCommand::AudioClipMove(_)
            | CanonicalCommand::AudioClipTrim(_)
            | CanonicalCommand::AudioClipSplit(_)
            | CanonicalCommand::AudioClipDuplicate(_)
            | CanonicalCommand::AudioClipMerge(_)
            | CanonicalCommand::AudioClipCrossfade(_)
            | CanonicalCommand::MidiClipList(_)
            | CanonicalCommand::MidiClipCreate(_)
            | CanonicalCommand::MidiClipAddAsset(_)
            | CanonicalCommand::MidiClipUpdate(_)
            | CanonicalCommand::MidiClipMove(_)
            | CanonicalCommand::MidiClipTrim(_)
            | CanonicalCommand::MidiClipMerge(_)
            | CanonicalCommand::MidiClipSplit(_)
            | CanonicalCommand::MidiClipDuplicate(_)
            | CanonicalCommand::MidiNoteAdd(_)
            | CanonicalCommand::MidiNoteInsert(_)
            | CanonicalCommand::MidiNoteUpdate(_)
            | CanonicalCommand::MidiNoteUpdateMany(_)
            | CanonicalCommand::MidiNoteRemoveMany(_)
            | CanonicalCommand::MidiNoteClear(_)
            | CanonicalCommand::MidiNoteQuantize(_)
            | CanonicalCommand::MidiNoteTransform(_)
            | CanonicalCommand::MidiNoteDuplicate(_)
            | CanonicalCommand::ClipRemove(_)
            | CanonicalCommand::ClipPaste(_)
            | CanonicalCommand::MusicMidiClipCreate(_)
            | CanonicalCommand::MusicMidiClipResize(_)
            | CanonicalCommand::MusicNoteInsert(_)
            | CanonicalCommand::MusicNoteList(_)
            | CanonicalCommand::MusicNoteGet(_)
            | CanonicalCommand::MusicNoteUpdate(_)
            | CanonicalCommand::MusicNoteRemove(_)
            | CanonicalCommand::MusicNoteTransform(_)
            | CanonicalCommand::MusicHarmonyResolve(_)
            | CanonicalCommand::MusicHarmonyList(_)
            | CanonicalCommand::MusicHarmonyInsert(_)
            | CanonicalCommand::MusicHarmonyUpdate(_)
            | CanonicalCommand::MusicHarmonyRemove(_)
            | CanonicalCommand::MusicHarmonyRealize(_)
            | CanonicalCommand::MusicPhraseInsert(_)
            | CanonicalCommand::MusicPhrasePreview(_)
            | CanonicalCommand::MusicRegionList(_)
            | CanonicalCommand::MusicRegionAdd(_)
            | CanonicalCommand::MusicRegionUpdate(_)
            | CanonicalCommand::MusicRegionRemove(_)
            | CanonicalCommand::InstrumentList(_)
            | CanonicalCommand::InstrumentTrackCreate(_)
            | CanonicalCommand::InstrumentApply(_)
            | CanonicalCommand::InstrumentMidiGet(_)
            | CanonicalCommand::InstrumentMidiSet(_)
            | CanonicalCommand::InstrumentVst3Set(_)
            | CanonicalCommand::InstrumentClear(_)
            | CanonicalCommand::EffectAdd(_)
            | CanonicalCommand::InternalEffectSet(_)
            | CanonicalCommand::EffectRemove(_)
            | CanonicalCommand::EffectReorder(_)
            | CanonicalCommand::DeviceBypass(_)
            | CanonicalCommand::DeviceParameterSet(_)
            | CanonicalCommand::MissingDisablePlugin(_) => WebAccess::Allowed,
            CanonicalCommand::TrackUpdate(params) => {
                if params.armed.is_some() || params.monitoring.is_some() {
                    WebAccess::ComputerOnly
                } else {
                    WebAccess::Allowed
                }
            }
            CanonicalCommand::TrackAudioInputSet(_)
            | CanonicalCommand::TrackAudioInputClear(_)
            | CanonicalCommand::TrackMidiInputSet(_)
            | CanonicalCommand::TrackMidiInputClear(_)
            | CanonicalCommand::TrackExternalAudioInputSet(_)
            | CanonicalCommand::TrackExternalAudioInputClear(_)
            | CanonicalCommand::ScoreValidate(_)
            | CanonicalCommand::ScoreInspect(_)
            | CanonicalCommand::ScoreSpec(_)
            | CanonicalCommand::AssetImportMidi(_)
            | CanonicalCommand::InstrumentSave(_)
            | CanonicalCommand::InstrumentExport(_)
            | CanonicalCommand::PluginStateImport(_)
            | CanonicalCommand::MissingRelink(_)
            | CanonicalCommand::MissingReplacePlugin(_) => WebAccess::ComputerOnly,
        },
        ControlCommand::Project(command) => match command {
            ProjectCommand::ProjectList(_)
            | ProjectCommand::ProjectCreate(_)
            | ProjectCommand::ProjectOpen(_)
            | ProjectCommand::ProjectDelete(_)
            | ProjectCommand::ProjectRename(_)
            | ProjectCommand::ProjectRestoreScore(_)
            | ProjectCommand::ProjectVisualSnapshot(_) => WebAccess::Allowed,
            ProjectCommand::ProjectImport(_)
            | ProjectCommand::ProjectImportScore(_)
            | ProjectCommand::ProjectScoreWritePluginState(_)
            | ProjectCommand::ProjectScoreWriteAudio(_)
            | ProjectCommand::MusicExportMidi(_)
            | ProjectCommand::ProjectExport(_)
            | ProjectCommand::ProjectExportScore(_)
            | ProjectCommand::ProjectExportVisual(_)
            | ProjectCommand::ProjectExportEvents(_) => WebAccess::ComputerOnly,
            ProjectCommand::ProjectRebuildScore(params) => {
                if params.path.is_none() && params.bindings.is_empty() {
                    WebAccess::Allowed
                } else {
                    WebAccess::ComputerOnly
                }
            }
        },
        ControlCommand::Runtime(command) => match command {
            RuntimeCommand::HostStatus(_)
            | RuntimeCommand::HostBootstrap(_)
            | RuntimeCommand::AuditionStart(_)
            | RuntimeCommand::AuditionStop(_)
            | RuntimeCommand::RuntimeProjectionGet(_)
            | RuntimeCommand::RuntimeProjectionRetry(_)
            | RuntimeCommand::TransportPlay(_)
            | RuntimeCommand::TransportPause(_)
            | RuntimeCommand::TransportStop(_)
            | RuntimeCommand::TransportGoToStart(_)
            | RuntimeCommand::TransportSeek(_)
            | RuntimeCommand::AudioStatus(_)
            | RuntimeCommand::AudioDiagnostics(_)
            | RuntimeCommand::AudioRecover(_)
            | RuntimeCommand::AudioStartupRetry(_)
            | RuntimeCommand::EmergencyMute(_)
            | RuntimeCommand::FeedbackProtectionReset(_)
            | RuntimeCommand::OutputOverloadReset(_)
            | RuntimeCommand::AssetPreview(_)
            | RuntimeCommand::AssetPreviewStop(_)
            | RuntimeCommand::InstrumentPreview(_)
            | RuntimeCommand::InstrumentPreviewStop(_)
            | RuntimeCommand::MidiPanic(_)
            | RuntimeCommand::PluginCatalogList(_)
            | RuntimeCommand::PluginCatalogRealtime(_)
            | RuntimeCommand::PluginCatalogOwnScore(_)
            | RuntimeCommand::RigList(_)
            | RuntimeCommand::DeviceInspect(_)
            | RuntimeCommand::DeviceParameterList(_)
            | RuntimeCommand::DeviceParameterGet(_)
            | RuntimeCommand::DeviceParameterFormat(_)
            | RuntimeCommand::PluginPresetList(_)
            | RuntimeCommand::PluginPresetGet(_)
            | RuntimeCommand::PluginPresetSet(_)
            | RuntimeCommand::MissingList(_)
            | RuntimeCommand::RecordStop(_)
            | RuntimeCommand::RecordStatus(_)
            | RuntimeCommand::RecordList(_)
            | RuntimeCommand::RecordRename(_)
            | RuntimeCommand::RecordArchive(_)
            | RuntimeCommand::RecordPromote(_)
            | RuntimeCommand::RecordTag(_)
            | RuntimeCommand::RecordDelete(_)
            | RuntimeCommand::RecordDuplicates(_)
            | RuntimeCommand::TakeActivate(_)
            | RuntimeCommand::TakePlaceSeparateClip(_)
            | RuntimeCommand::TakeVariantSet(_)
            | RuntimeCommand::TakeComparisonStart(_)
            | RuntimeCommand::TakeComparisonSwitch(_)
            | RuntimeCommand::TakeComparisonStop(_)
            | RuntimeCommand::JobGet(_)
            | RuntimeCommand::JobCancel(_)
            | RuntimeCommand::LibrarySearch(_)
            | RuntimeCommand::LibraryAssetUpdate(_)
            | RuntimeCommand::LibraryRelated(_)
            | RuntimeCommand::LibraryInstrumentList(_)
            | RuntimeCommand::LibraryInstrumentFavoriteSet(_)
            | RuntimeCommand::LibraryInstrumentCategoryList(_)
            | RuntimeCommand::LibraryInstrumentCategorySet(_)
            | RuntimeCommand::LibraryInstrumentTagsSet(_)
            | RuntimeCommand::LibraryInstrumentCollectionList(_)
            | RuntimeCommand::LibraryInstrumentCollectionCreate(_)
            | RuntimeCommand::LibraryInstrumentCollectionRename(_)
            | RuntimeCommand::LibraryInstrumentCollectionDelete(_)
            | RuntimeCommand::LibraryInstrumentCollectionMembershipSet(_) => WebAccess::Allowed,
            RuntimeCommand::HostShutdown(_)
            | RuntimeCommand::HostInfo(_)
            | RuntimeCommand::AudioProbe(_)
            | RuntimeCommand::AudioChannelsProbe(_)
            | RuntimeCommand::AudioDriverGet(_)
            | RuntimeCommand::AudioDriverSet(_)
            | RuntimeCommand::MasterGainPreview(_)
            | RuntimeCommand::SendLevelPreview(_)
            | RuntimeCommand::SidechainSendLevelPreview(_)
            | RuntimeCommand::ChannelMixPreview(_)
            | RuntimeCommand::AutomationPreview(_)
            | RuntimeCommand::InternalEffectPreview(_)
            | RuntimeCommand::DeviceParameterPreview(_)
            | RuntimeCommand::MidiListeningEnable(_)
            | RuntimeCommand::MidiListeningDisable(_)
            | RuntimeCommand::MidiSend(_)
            | RuntimeCommand::MidiTargetSet(_)
            | RuntimeCommand::PluginScan(_)
            | RuntimeCommand::PluginScanStart(_)
            | RuntimeCommand::PluginEditorOpen(_)
            | RuntimeCommand::PluginAuditionOpen(_)
            | RuntimeCommand::PluginStateGet(_)
            | RuntimeCommand::PluginStateSet(_)
            | RuntimeCommand::PluginStateInspect(_)
            | RuntimeCommand::PluginStateRead(_)
            | RuntimeCommand::PluginStatePatch(_)
            | RuntimeCommand::RigCreate(_)
            | RuntimeCommand::RigUpdate(_)
            | RuntimeCommand::RigDuplicate(_)
            | RuntimeCommand::RigDelete(_)
            | RuntimeCommand::RigEffectAdd(_)
            | RuntimeCommand::RigEffectRemove(_)
            | RuntimeCommand::RigEffectMove(_)
            | RuntimeCommand::RigEffectUpdate(_)
            | RuntimeCommand::RigEffectNativeSet(_)
            | RuntimeCommand::RigEffectParameterList(_)
            | RuntimeCommand::RigStart(_)
            | RuntimeCommand::RigStop(_)
            | RuntimeCommand::RigEditorOpen(_)
            | RuntimeCommand::RecordStart(_)
            | RuntimeCommand::RenderStart(_)
            | RuntimeCommand::RenderStems(_)
            | RuntimeCommand::RenderRemix(_)
            | RuntimeCommand::RenderCapture(_)
            | RuntimeCommand::RenderExport(_)
            | RuntimeCommand::RenderList(_)
            | RuntimeCommand::RenderDelete(_)
            | RuntimeCommand::AnalysisMeasure(_)
            | RuntimeCommand::AnalysisLevels(_) => WebAccess::ComputerOnly,
            RuntimeCommand::AnalysisInspect(params) => {
                if params.path.is_none() {
                    WebAccess::Allowed
                } else {
                    WebAccess::ComputerOnly
                }
            }
        },
    }
}

fn normalize_batch_params(command: &str, params: &mut Value) {
    let Value::Object(map) = params else {
        return;
    };
    if command == "automation.set" {
        if let Some(Value::Object(target)) = map.get_mut("target") {
            rename_reference(target, "trackName", "trackId", "track:web");
            rename_reference(target, "busName", "busId", "bus:web");
        }
        if let Some(Value::Array(points)) = map.get_mut("points") {
            for point in points {
                let Value::Object(point) = point else {
                    continue;
                };
                if point.contains_key("position") && !point.contains_key("tick") {
                    point.remove("position");
                    point.insert("tick".into(), Value::Number(0.into()));
                }
            }
        }
    }
    if let Some(Value::Object(owner)) = map.get_mut("owner")
        && owner.contains_key("name")
        && !owner.contains_key("id")
    {
        let id = match owner.get("kind").and_then(Value::as_str) {
            Some("bus") => "bus:web",
            _ => "track:web",
        };
        owner.remove("name");
        owner.insert("id".into(), Value::String(id.into()));
    }
    rename_reference(map, "trackName", "trackId", "track:web");
    rename_reference(map, "busName", "busId", "bus:web");
    rename_reference(map, "returnBusName", "returnBusId", "bus:web");
    if map.remove("clipName").is_some() {
        map.remove("trackId");
        map.remove("trackName");
        map.insert("clipId".into(), Value::String("clip:web".into()));
    }
    replace_bindings(params);
}

fn rename_reference(
    map: &mut serde_json::Map<String, Value>,
    from: &str,
    to: &str,
    placeholder: &str,
) {
    if map.contains_key(from) && !map.contains_key(to) {
        map.remove(from);
        map.insert(to.to_owned(), Value::String(placeholder.to_owned()));
    }
}

fn replace_bindings(value: &mut Value) {
    match value {
        Value::String(text) if text.starts_with('@') => *text = "device:web".into(),
        Value::Array(items) => {
            for item in items {
                replace_bindings(item);
            }
        }
        Value::Object(map) => {
            for item in map.values_mut() {
                replace_bindings(item);
            }
        }
        _ => {}
    }
}

fn check_batch_access(params: &SessionApplyParams) -> Result<(), CommandRejection> {
    for operation in &params.operations {
        let mut params = operation.params.clone();
        normalize_batch_params(&operation.command, &mut params);
        let command = ControlCommand::decode(&operation.command, params)
            .map_err(|error| CommandRejection::Protocol(error.into()))?;
        if web_access(&command) == WebAccess::ComputerOnly {
            return Err(CommandRejection::ComputerOnly);
        }
    }
    Ok(())
}

fn prepare_body(body: &[u8]) -> Result<PreparedCommand, CommandRejection> {
    let request: CommandRequest = serde_json::from_slice(body).map_err(|error| {
        CommandRejection::Protocol(ProtocolError::new(
            ErrorCode::InvalidRequest,
            format!("invalid request body: {error}"),
        ))
    })?;
    if !request.params.is_object() {
        return Err(CommandRejection::Protocol(ProtocolError::new(
            ErrorCode::InvalidRequest,
            "params must be an object",
        )));
    }
    let command = ControlCommand::decode(&request.command, request.params)
        .map_err(|error| CommandRejection::Protocol(error.into()))?;
    if web_access(&command) == WebAccess::ComputerOnly {
        return Err(CommandRejection::ComputerOnly);
    }
    if let ControlCommand::Canonical(CanonicalCommand::SessionApply(params)) = &command {
        check_batch_access(params)?;
    }
    let expected_project_id = match command.policy().scope {
        CommandScope::Host => None,
        CommandScope::Project { .. } => match request.expected_project_id {
            Some(project_id) => Some(project_id),
            None => {
                return Err(CommandRejection::Protocol(ProtocolError::new(
                    ErrorCode::InvalidRequest,
                    "expectedProjectId is required for project commands",
                )));
            }
        },
    };
    Ok(PreparedCommand {
        command,
        expected_project_id,
    })
}

fn status_for_code(code: ErrorCode) -> StatusCode {
    match code {
        ErrorCode::InvalidRequest => StatusCode::BAD_REQUEST,
        ErrorCode::Conflict => StatusCode::CONFLICT,
        ErrorCode::CommandFailed => StatusCode::UNPROCESSABLE_ENTITY,
        ErrorCode::HostUnavailable | ErrorCode::RuntimeUnavailable => {
            StatusCode::SERVICE_UNAVAILABLE
        }
    }
}

pub(super) fn error_response(error: ProtocolError) -> Response {
    (status_for_code(error.code), Json(error)).into_response()
}

fn computer_only_response() -> Response {
    (
        StatusCode::FORBIDDEN,
        [(header::CONTENT_TYPE, "application/json")],
        COMPUTER_ONLY_BODY,
    )
        .into_response()
}

pub(super) async fn execute(State(state): State<AppState>, request: Request) -> Response {
    let body = match axum::body::to_bytes(request.into_body(), MAX_COMMAND_BODY_BYTES).await {
        Ok(body) => body,
        Err(error) => {
            return (
                StatusCode::PAYLOAD_TOO_LARGE,
                Json(ProtocolError::new(
                    ErrorCode::InvalidRequest,
                    format!("request body exceeds {MAX_COMMAND_BODY_BYTES} bytes: {error}"),
                )),
            )
                .into_response();
        }
    };
    let prepared = match prepare_body(&body) {
        Ok(prepared) => prepared,
        Err(CommandRejection::ComputerOnly) => {
            tracing::warn!(check = "command", "web command requires the computer");
            return computer_only_response();
        }
        Err(CommandRejection::Protocol(error)) => return error_response(error),
    };
    let client = Arc::clone(&state.client);
    let PreparedCommand {
        command,
        expected_project_id,
    } = prepared;
    let result = tokio::task::spawn_blocking(move || {
        let request_id = client.next_request_id("riffra-web");
        client.dispatch_with_project_binding(request_id, command, expected_project_id)
    })
    .await;
    match result {
        Ok(Ok(response)) if response.ok => match response.result {
            Some(result) => Json(result.value).into_response(),
            None => error_response(ProtocolError::new(
                ErrorCode::CommandFailed,
                "Host response did not contain a result",
            )),
        },
        Ok(Ok(response)) => error_response(response.error.unwrap_or_else(|| {
            ProtocolError::new(
                ErrorCode::CommandFailed,
                "Host returned a failure without an error",
            )
        })),
        Ok(Err(error)) => error_response(error),
        Err(error) => error_response(ProtocolError::new(
            ErrorCode::HostUnavailable,
            format!("web command task failed: {error}"),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prepared(command: &str, params: Value) -> Result<PreparedCommand, CommandRejection> {
        let body = serde_json::json!({
            "command": command,
            "params": params,
            "expectedProjectId": "project:1",
        });
        prepare_body(&serde_json::to_vec(&body).unwrap())
    }

    #[test]
    fn computer_only_commands_are_not_exposed() {
        // Arrange
        let commands = [
            ("host.shutdown", serde_json::json!({})),
            ("host.info", serde_json::json!({})),
            ("render.start", serde_json::json!({})),
            ("record.start", serde_json::json!({})),
            ("audio.probe", serde_json::json!({})),
            ("audio.driver.get", serde_json::json!({})),
            ("midi.listening.enable", serde_json::json!({})),
            ("midi.target.set", serde_json::json!({"trackId": null})),
            ("plugin.scan", serde_json::json!({})),
            ("plugin.scan.start", serde_json::json!({})),
            ("rig.stop", serde_json::json!({})),
            ("analysis.measure", serde_json::json!({"ranges": []})),
            ("score.validate", serde_json::json!({"path": "song.yaml"})),
            ("asset.import-midi", serde_json::json!({"path": "song.mid"})),
            (
                "missing.relink",
                serde_json::json!({"assetId": "a", "newPath": "x"}),
            ),
            ("project.import", serde_json::json!({"path": "song.riffra"})),
            (
                "project.export",
                serde_json::json!({"output": "song.riffra"}),
            ),
            (
                "music.export-midi",
                serde_json::json!({"clipId": "clip:1", "output": "x.mid"}),
            ),
            (
                "audio.master-gain.preview",
                serde_json::json!({"gainDb": 0.0}),
            ),
            (
                "track.update",
                serde_json::json!({"trackId": "track:1", "armed": true}),
            ),
            (
                "track.update",
                serde_json::json!({"trackId": "track:1", "monitoring": "on"}),
            ),
            (
                "track.audio-input.set",
                serde_json::json!({"trackId": "track:1", "channelIndex": 0}),
            ),
            (
                "track.audio-input.clear",
                serde_json::json!({"trackId": "track:1"}),
            ),
            (
                "track.midi-input.set",
                serde_json::json!({"trackId": "track:1"}),
            ),
            (
                "track.midi-input.clear",
                serde_json::json!({"trackId": "track:1"}),
            ),
            (
                "track.external-audio-input.set",
                serde_json::json!({"trackId": "track:1", "sourceTrackIds": []}),
            ),
            (
                "track.external-audio-input.clear",
                serde_json::json!({"trackId": "track:1"}),
            ),
        ];

        // Act / Assert
        for (command, params) in commands {
            assert!(
                matches!(
                    prepared(command, params),
                    Err(CommandRejection::ComputerOnly)
                ),
                "{command}"
            );
        }
    }

    #[test]
    fn commands_taking_a_computer_path_are_exposed_only_without_it() {
        // Arrange / Act / Assert
        assert!(prepared("transport.play", serde_json::json!({})).is_ok());
        assert!(prepared("asset.preview", serde_json::json!({"assetId": "asset:1"})).is_ok());
        assert!(
            prepared(
                "instrument.preview",
                serde_json::json!({"instrumentId": "builtin:01-bass"})
            )
            .is_ok()
        );
        assert!(prepared("analysis.inspect", serde_json::json!({})).is_ok());
        assert!(
            prepared(
                "analysis.inspect",
                serde_json::json!({"assetId": "asset:1"})
            )
            .is_ok()
        );
        assert!(matches!(
            prepared("analysis.inspect", serde_json::json!({"path": "clip.wav"})),
            Err(CommandRejection::ComputerOnly)
        ));
        assert!(prepared("project.rebuild-score", serde_json::json!({})).is_ok());
        assert!(matches!(
            prepared(
                "project.rebuild-score",
                serde_json::json!({"path": "song.yaml"})
            ),
            Err(CommandRejection::ComputerOnly)
        ));
        assert!(matches!(
            prepared(
                "project.rebuild-score",
                serde_json::json!({"bindings": {"lead": "lead.json"}})
            ),
            Err(CommandRejection::ComputerOnly)
        ));
        assert!(
            prepared(
                "effect.add",
                serde_json::json!({
                    "owner": {"kind": "track", "id": "track:1"},
                    "pluginPath": "known.vst3"
                })
            )
            .is_ok()
        );
    }

    #[test]
    fn batch_access_rejects_nested_computer_only_commands() {
        // Arrange
        let state = serde_json::json!({
            "schemaVersion": 2,
            "pluginIdentifier": "drums-class",
            "pluginPath": "Drums.vst3",
            "parameterValues": [],
        });
        let operations = [
            serde_json::json!({
                "command": "plugin.state.import",
                "params": {
                    "owner": {"kind": "track", "name": "Drums"},
                    "deviceId": "@synth",
                    "state": state,
                },
            }),
            serde_json::json!({
                "command": "track.update",
                "params": {"trackName": "Drums", "armed": true},
            }),
            serde_json::json!({
                "command": "track.update",
                "params": {"trackId": "track:1", "monitoring": "auto"},
            }),
            serde_json::json!({
                "command": "track.audio-input.set",
                "params": {"trackName": "Drums", "channelIndex": 0},
            }),
            serde_json::json!({
                "command": "track.external-audio-input.clear",
                "params": {"trackId": "track:1"},
            }),
        ];

        // Act / Assert
        for operation in operations {
            let result = prepared(
                "session.apply",
                serde_json::json!({"operations": [operation]}),
            );
            assert!(matches!(result, Err(CommandRejection::ComputerOnly)));
        }
    }

    #[test]
    fn batch_access_allows_name_references_and_device_bindings() {
        // Arrange
        let params = serde_json::json!({
            "operations": [
                {"command": "track.add", "params": {"name": "Lead", "kind": "instrument"}},
                {"command": "music.midi-clip.create", "params": {
                    "trackName": "Lead", "name": "Verse", "start": "1:1", "end": "5:1",
                }},
                {"command": "music.note.insert", "params": {
                    "trackName": "Lead", "clipName": "Verse",
                    "notes": [{"pitch": "C4", "position": "1:1", "duration": "1/4"}],
                }},
                {"command": "mixer.bus.add", "params": {"name": "FX", "kind": "return"}},
                {"command": "mixer.output.set", "params": {"trackName": "Lead", "busName": "FX"}},
                {"command": "mixer.send.add", "params": {
                    "trackName": "Lead", "returnBusName": "FX", "levelDb": -6,
                }},
                {"command": "effect.add", "params": {
                    "owner": {"kind": "bus", "name": "FX"}, "pluginPath": "fx.vst3",
                }, "bind": "synth"},
                {"command": "device.parameter.set", "params": {
                    "owner": {"kind": "bus", "name": "FX"}, "deviceId": "@synth",
                    "parameterIndex": 0, "value": 0.5,
                }},
                {"command": "automation.set", "params": {
                    "target": {"kind": "trackMix", "trackName": "Lead", "parameter": "volume"},
                    "interpolation": "linear",
                    "points": [{"id": "p1", "position": "1:1", "value": -6}],
                }},
                {"command": "track.update", "params": {
                    "trackName": "Lead", "name": "Keys", "gainDb": -3, "pan": 0,
                    "muted": false, "solo": true, "color": "#fff", "panLaw": "equalPower",
                }},
            ],
        });

        // Act
        let result = prepared("session.apply", params);

        // Assert
        assert!(result.is_ok());
    }

    #[test]
    fn project_commands_require_expected_project_id_and_host_commands_ignore_it() {
        // Arrange
        let missing = serde_json::to_vec(&serde_json::json!({
            "command": "history.list",
            "params": {},
            "expectedProjectId": null,
        }))
        .unwrap();
        let present = serde_json::to_vec(&serde_json::json!({
            "command": "history.list",
            "params": {},
            "expectedProjectId": "project:1",
        }))
        .unwrap();
        let host = serde_json::to_vec(&serde_json::json!({
            "command": "project.list",
            "params": {},
            "expectedProjectId": "project:1",
        }))
        .unwrap();
        let non_object = serde_json::to_vec(&serde_json::json!({
            "command": "history.list",
            "params": [],
            "expectedProjectId": "project:1",
        }))
        .unwrap();

        // Act
        let missing = prepare_body(&missing);
        let present = prepare_body(&present).unwrap();
        let host = prepare_body(&host).unwrap();
        let non_object = prepare_body(&non_object);

        // Assert
        assert!(matches!(
            missing,
            Err(CommandRejection::Protocol(error))
                if error.code == ErrorCode::InvalidRequest
        ));
        assert_eq!(present.expected_project_id.as_deref(), Some("project:1"));
        assert_eq!(host.expected_project_id, None);
        assert!(matches!(
            non_object,
            Err(CommandRejection::Protocol(error))
                if error.code == ErrorCode::InvalidRequest
        ));
    }

    #[test]
    fn error_codes_map_to_http_statuses() {
        // Arrange
        let cases = [
            (ErrorCode::InvalidRequest, StatusCode::BAD_REQUEST),
            (ErrorCode::Conflict, StatusCode::CONFLICT),
            (ErrorCode::CommandFailed, StatusCode::UNPROCESSABLE_ENTITY),
            (ErrorCode::HostUnavailable, StatusCode::SERVICE_UNAVAILABLE),
            (
                ErrorCode::RuntimeUnavailable,
                StatusCode::SERVICE_UNAVAILABLE,
            ),
        ];

        // Act
        let statuses = cases.map(|(code, _)| status_for_code(code));

        // Assert
        for ((_, expected), actual) in cases.into_iter().zip(statuses) {
            assert_eq!(actual, expected);
        }
    }
}
