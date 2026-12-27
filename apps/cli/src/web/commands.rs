//! Control Command execution for the web gateway.

use super::{AppState, guard};
use axum::{
    Json,
    extract::{Request, State},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use riffra_api::{CanonicalCommand, CommandScope, ControlCommand, ProjectCommand, RuntimeCommand};
use riffra_control::{ErrorCode, ProtocolError};
use serde::Deserialize;
use serde_json::Value;
use std::sync::Arc;

const MAX_COMMAND_BODY_BYTES: usize = 1024 * 1024;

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
    Forbidden,
    Protocol(ProtocolError),
}

fn is_exposed(command: &ControlCommand) -> bool {
    matches!(
        command,
        ControlCommand::Runtime(RuntimeCommand::HostBootstrap(_))
            | ControlCommand::Runtime(RuntimeCommand::AudioStatus(_))
            | ControlCommand::Runtime(RuntimeCommand::RuntimeProjectionGet(_))
            | ControlCommand::Project(ProjectCommand::ProjectList(_))
            | ControlCommand::Project(ProjectCommand::ProjectOpen(_))
            | ControlCommand::Canonical(CanonicalCommand::TrackUpdate(_))
            | ControlCommand::Canonical(CanonicalCommand::MixBusUpdate(_))
            | ControlCommand::Canonical(CanonicalCommand::MasterGainSet(_))
            | ControlCommand::Runtime(RuntimeCommand::LibraryInstrumentList(_))
            | ControlCommand::Canonical(CanonicalCommand::InstrumentApply(_))
            | ControlCommand::Runtime(RuntimeCommand::PluginPresetList(_))
            | ControlCommand::Runtime(RuntimeCommand::PluginPresetGet(_))
            | ControlCommand::Runtime(RuntimeCommand::PluginPresetSet(_))
            | ControlCommand::Canonical(CanonicalCommand::HistoryList(_))
            | ControlCommand::Canonical(CanonicalCommand::HistoryDiff(_))
            | ControlCommand::Canonical(CanonicalCommand::Undo(_))
            | ControlCommand::Canonical(CanonicalCommand::Redo(_))
            | ControlCommand::Canonical(CanonicalCommand::HistoryRestore(_))
            | ControlCommand::Runtime(RuntimeCommand::AuditionRender(_))
            | ControlCommand::Runtime(RuntimeCommand::JobGet(_))
            | ControlCommand::Runtime(RuntimeCommand::JobCancel(_))
    )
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
    if !is_exposed(&command) {
        return Err(CommandRejection::Forbidden);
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
        Err(CommandRejection::Forbidden) => {
            tracing::warn!(check = "command", "web command was rejected");
            return guard::forbidden_response();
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

    #[test]
    fn dangerous_commands_are_not_exposed() {
        // Arrange
        let commands = ["host.shutdown", "render.start", "transport.play"];

        // Act
        let results = commands.map(|command| {
            let body = serde_json::json!({
                "command": command,
                "params": {},
                "expectedProjectId": null,
            });
            prepare_body(&serde_json::to_vec(&body).unwrap())
        });

        // Assert
        for (command, result) in commands.into_iter().zip(results) {
            assert!(
                matches!(result, Err(CommandRejection::Forbidden)),
                "{command}"
            );
        }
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
