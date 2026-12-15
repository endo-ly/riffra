//! Translation between MCP tool calls and Control Commands.

use riffra_control::{ControlResponse, ErrorCode, ProtocolError};
use riffra_runtime::api::client::{
    self, HostSessionClient, JOB_POLL_INTERVAL, job_status_from_response,
};
use riffra_runtime::api::output::JobState;
use riffra_runtime::api::params::IdParams;
use riffra_runtime::api::{ControlCommand, RuntimeCommand, compact_agent_response, decode_params};
use rmcp::model::{CallToolResult, ContentBlock, JsonObject};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::time::sleep;
use tokio_util::sync::CancellationToken;

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct JobWaitParams {
    id: String,
    timeout_ms: Option<u64>,
}

enum PreparedCall {
    JobWait {
        params: Value,
    },
    Command {
        name: String,
        command: ControlCommand,
        expected_project_id: Option<String>,
    },
}

/// Executes one validated MCP tool call.
pub(crate) async fn execute(
    bridge: Arc<HostSessionClient>,
    tool: &'static crate::tools::ToolDef,
    action: Option<&'static str>,
    command_name: &'static str,
    validator: Arc<jsonschema::Validator>,
    arguments: JsonObject,
    cancellation: CancellationToken,
) -> CallToolResult {
    let prepared = tokio::task::spawn_blocking(move || {
        prepare_call(tool.name, action, command_name, &validator, arguments)
    })
    .await;
    let prepared = match prepared {
        Ok(Ok(prepared)) => prepared,
        Ok(Err(error)) => return tool_error(error),
        Err(error) => {
            return tool_error(ProtocolError::new(
                ErrorCode::CommandFailed,
                format!("MCP tool preparation failed: {error}"),
            ));
        }
    };
    match prepared {
        PreparedCall::JobWait { params } => wait_for_job(bridge, params, cancellation).await,
        PreparedCall::Command {
            name,
            command,
            expected_project_id,
        } => {
            let response =
                tokio::task::spawn_blocking(move || bridge.request(command, expected_project_id))
                    .await;
            match response {
                Ok(Ok(response)) => response_result(&name, response),
                Ok(Err(error)) => tool_error(error),
                Err(error) => tool_error(ProtocolError::new(
                    ErrorCode::CommandFailed,
                    format!("Host request task failed: {error}"),
                )),
            }
        }
    }
}

fn prepare_call(
    tool_name: &'static str,
    action: Option<&'static str>,
    command_name: &'static str,
    validator: &jsonschema::Validator,
    mut arguments: JsonObject,
) -> Result<PreparedCall, ProtocolError> {
    if let Some(params) = arguments.get_mut("params")
        && let Err(message) = client::resolve_field_files(command_name, params)
    {
        return Err(ProtocolError::new(ErrorCode::InvalidRequest, message)
            .with_details(json!({ "path": "/params" })));
    }
    let input = Value::Object(arguments.clone());
    if let Some(error) = validator.iter_errors(&input).next() {
        let details = json!({
            "path": error.instance_path().to_string(),
            "message": error.to_string(),
        });
        return Err(ProtocolError::new(
            ErrorCode::InvalidRequest,
            format!("invalid arguments for {tool_name}: {error}"),
        )
        .with_details(details));
    }
    arguments.remove("action");
    let params = arguments.remove("params").unwrap_or_else(|| json!({}));
    let expected_project_id = arguments
        .remove("expectedProjectId")
        .and_then(|value| value.as_str().map(str::to_owned));
    if !arguments.is_empty() {
        let unknown = arguments.keys().cloned().collect::<Vec<_>>().join(", ");
        return Err(ProtocolError::new(
            ErrorCode::InvalidRequest,
            format!("unknown arguments for {tool_name}: {unknown}"),
        ));
    }
    if tool_name == "job" && action == Some("wait") {
        return Ok(PreparedCall::JobWait { params });
    }
    let mut command = ControlCommand::decode(command_name, params)?;
    client::prepare_command(&mut command)
        .map_err(|message| ProtocolError::new(ErrorCode::InvalidRequest, message))?;
    Ok(PreparedCall::Command {
        name: command.name().to_owned(),
        command,
        expected_project_id,
    })
}

async fn wait_for_job(
    bridge: Arc<HostSessionClient>,
    params: Value,
    cancellation: CancellationToken,
) -> CallToolResult {
    let params = match decode_params::<JobWaitParams>(params) {
        Ok(params) => params,
        Err(error) => return tool_error(error.into()),
    };
    let deadline = params
        .timeout_ms
        .map(|timeout| Instant::now() + Duration::from_millis(timeout));
    loop {
        let job_id = params.id.clone();
        let bridge_for_request = Arc::clone(&bridge);
        let job_request_id = job_id.clone();
        let response = tokio::task::spawn_blocking(move || {
            bridge_for_request.request(
                RuntimeCommand::JobGet(IdParams { id: job_request_id }).into(),
                None,
            )
        })
        .await;
        let response = match response {
            Ok(Ok(response)) => response,
            Ok(Err(error)) => return tool_error(error),
            Err(error) => {
                return tool_error(ProtocolError::new(
                    ErrorCode::CommandFailed,
                    format!("Host job request task failed: {error}"),
                ));
            }
        };
        if !response.ok {
            return tool_error(response.error.unwrap_or_else(|| {
                ProtocolError::new(
                    ErrorCode::CommandFailed,
                    "Host returned an invalid job.get failure",
                )
            }));
        }
        let status = match job_status_from_response(&response) {
            Ok(Some(status)) => status,
            Ok(None) => {
                return tool_error(ProtocolError::new(
                    ErrorCode::CommandFailed,
                    format!("background job was not found: {}", params.id),
                ));
            }
            Err(error) => return tool_error(error),
        };
        let state = status.state();
        match state {
            JobState::Completed => return response_result("job.get", response),
            JobState::Failed | JobState::Cancelled => {
                return tool_error(
                    ProtocolError::new(
                        ErrorCode::CommandFailed,
                        format!("background job {} {}", params.id, state_name(state)),
                    )
                    .with_details(json!({
                        "jobId": params.id,
                        "state": state_name(state),
                        "job": status,
                    })),
                );
            }
            JobState::Queued | JobState::Running | JobState::Cancelling => {}
        }
        if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            return tool_error(
                ProtocolError::new(
                    ErrorCode::CommandFailed,
                    format!("timed out waiting for background job: {}", params.id),
                )
                .with_details(json!({
                    "jobId": params.id,
                    "state": state_name(state),
                    "job": status,
                })),
            );
        }
        tokio::select! {
            () = sleep(JOB_POLL_INTERVAL) => {}
            () = cancellation.cancelled() => {
                return tool_error(
                    ProtocolError::new(
                        ErrorCode::CommandFailed,
                        format!("waiting for background job was cancelled: {}", params.id),
                    )
                    .with_details(json!({
                        "jobId": params.id,
                        "state": state_name(state),
                        "job": status,
                    })),
                );
            }
        }
    }
}

fn state_name(state: JobState) -> &'static str {
    match state {
        JobState::Queued => "queued",
        JobState::Running => "running",
        JobState::Cancelling => "cancelling",
        JobState::Cancelled => "cancelled",
        JobState::Completed => "completed",
        JobState::Failed => "failed",
    }
}

fn response_result(command: &str, response: ControlResponse) -> CallToolResult {
    if !response.ok {
        return tool_error(response.error.unwrap_or_else(|| {
            ProtocolError::new(
                ErrorCode::CommandFailed,
                "Host returned an invalid failure response",
            )
        }));
    }
    let response = compact_agent_response(response);
    let mut payload = Map::new();
    payload.insert("command".into(), json!(command));
    payload.insert("sequence".into(), json!(response.sequence));
    payload.insert(
        "result".into(),
        match response.result {
            Some(result) => json!({
                "type": result.result_type,
                "value": result.value,
            }),
            None => Value::Null,
        },
    );
    CallToolResult::structured(Value::Object(payload))
}

pub(crate) fn tool_error(error: ProtocolError) -> CallToolResult {
    let payload = json!({ "error": error });
    let text = serde_json::to_string(&payload).unwrap_or_else(|_| "tool call failed".into());
    let mut result = CallToolResult::error(vec![ContentBlock::text(text)]);
    result.structured_content = Some(payload);
    result
}
