//! Control Command execution for the web gateway.

use super::AppState;
use axum::{
    Json,
    extract::{Request, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};
use riffra_api::params::SessionApplyParams;
use riffra_api::{
    CanonicalCommand, CommandScope, ControlCommand, WebAccess, web_access_for_params,
};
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

#[derive(Debug)]
enum CommandRejection {
    ComputerOnly,
    Protocol(ProtocolError),
}

fn check_batch_access(params: &SessionApplyParams) -> Result<(), CommandRejection> {
    for operation in &params.operations {
        let access =
            web_access_for_params(&operation.command, &operation.params).ok_or_else(|| {
                CommandRejection::Protocol(ProtocolError::new(
                    ErrorCode::InvalidRequest,
                    format!("unknown command: {}", operation.command),
                ))
            })?;
        if access == WebAccess::ComputerOnly {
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
    if command.web_access() == WebAccess::ComputerOnly {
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
            ("render.start", serde_json::json!({})),
            ("score.validate", serde_json::json!({"path": "song.yaml"})),
            ("project.import", serde_json::json!({"path": "song.riffra"})),
            (
                "track.update",
                serde_json::json!({"trackId": "track:1", "armed": true}),
            ),
            (
                "track.update",
                serde_json::json!({"trackId": "track:1", "monitoring": "on"}),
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
        assert!(matches!(
            prepared(
                "effect.add",
                serde_json::json!({
                    "owner": {"kind": "track", "id": "track:1"},
                    "pluginPath": "known.vst3"
                })
            ),
            Err(CommandRejection::ComputerOnly)
        ));
        assert!(
            prepared(
                "effect.add",
                serde_json::json!({
                    "owner": {"kind": "track", "id": "track:1"},
                    "native": {"effectType": {"kind": "delay"}}
                })
            )
            .is_ok()
        );
        assert!(
            prepared(
                "effect.add",
                serde_json::json!({
                    "owner": {"kind": "track", "id": "track:1"},
                    "pluginId": "reverb-class"
                })
            )
            .is_ok()
        );
        assert!(matches!(
            prepared(
                "instrument.vst3.set",
                serde_json::json!({
                    "trackId": "track:1",
                    "pluginPath": "known.vst3"
                })
            ),
            Err(CommandRejection::ComputerOnly)
        ));
        assert!(
            prepared(
                "instrument.vst3.set",
                serde_json::json!({
                    "trackId": "track:1",
                    "pluginId": "bass-class"
                })
            )
            .is_ok()
        );
        assert!(matches!(
            prepared(
                "instrument.track.create",
                serde_json::json!({
                    "name": "Keys",
                    "source": {"kind": "vst3", "pluginPath": "Keys.vst3"}
                })
            ),
            Err(CommandRejection::ComputerOnly)
        ));
        assert!(
            prepared(
                "instrument.track.create",
                serde_json::json!({
                    "name": "Keys",
                    "source": {"kind": "library", "instrumentId": "builtin:01-bass"}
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
            serde_json::json!({
                "command": "effect.add",
                "params": {
                    "owner": {"kind": "track", "name": "Drums"},
                    "pluginPath": "Reverb.vst3",
                },
            }),
            serde_json::json!({
                "command": "instrument.vst3.set",
                "params": {"trackName": "Drums", "pluginPath": "Keys.vst3"},
            }),
            serde_json::json!({
                "command": "instrument.track.create",
                "params": {
                    "name": "Keys",
                    "source": {"kind": "vst3", "pluginPath": "Keys.vst3"},
                },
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
                    "owner": {"kind": "bus", "name": "FX"}, "native": {"effectType": {"kind": "delay"}},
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
