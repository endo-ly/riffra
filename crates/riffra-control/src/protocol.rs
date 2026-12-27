use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fmt;
use std::time::Duration;

/// Machine-readable failure classes exposed by the local control boundary.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ErrorCode {
    InvalidRequest,
    CommandFailed,
    Conflict,
    HostUnavailable,
    RuntimeUnavailable,
}

impl ErrorCode {
    /// Returns the JSON spelling used by the protocol.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::InvalidRequest => "invalidRequest",
            Self::CommandFailed => "commandFailed",
            Self::Conflict => "conflict",
            Self::HostUnavailable => "hostUnavailable",
            Self::RuntimeUnavailable => "runtimeUnavailable",
        }
    }
}

impl fmt::Display for ErrorCode {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// Structured error returned by a control server.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProtocolError {
    pub code: ErrorCode,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<Value>,
}

impl fmt::Display for ProtocolError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for ProtocolError {}

impl ProtocolError {
    /// Creates an error without machine-readable details.
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            details: None,
        }
    }

    pub fn with_details(mut self, details: Value) -> Self {
        self.details = Some(details);
        self
    }

    /// Creates a conflict with the revisions used for the failed precondition.
    pub fn conflict(expected_sequence: u64, current_sequence: u64) -> Self {
        Self {
            code: ErrorCode::Conflict,
            message: "canonical state changed".into(),
            details: Some(serde_json::json!({
                "expectedSequence": expected_sequence,
                "currentSequence": current_sequence,
            })),
        }
    }

    /// Creates a conflict for a request created against another active Project.
    pub fn project_conflict(expected_project_id: &str, current_project_id: &str) -> Self {
        Self {
            code: ErrorCode::Conflict,
            message: "active project changed".into(),
            details: Some(serde_json::json!({
                "expectedProjectId": expected_project_id,
                "currentProjectId": current_project_id,
            })),
        }
    }
}

/// Deadline class for one local control request.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum RequestTimeoutProfile {
    /// The standard command deadline of 60 seconds.
    #[default]
    Standard,
    /// The extended deadline of 180 seconds for plugin state I/O.
    ExtendedPluginIo,
}

impl RequestTimeoutProfile {
    /// Returns the deadline for this profile.
    pub const fn deadline(self) -> Duration {
        match self {
            Self::Standard => Duration::from_secs(60),
            Self::ExtendedPluginIo => Duration::from_secs(180),
        }
    }

    const fn is_standard(&self) -> bool {
        matches!(self, Self::Standard)
    }
}

/// Who sent a control request.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum RequestOrigin {
    /// A person operating the Desktop.
    Person,
    /// MCP and the command-line client.
    Agent,
}

/// One command request sent over JSON Lines or a framed local transport.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ControlRequest {
    pub request_id: String,
    /// Who sent this request; a request without it is rejected.
    pub origin: RequestOrigin,
    pub command: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_project_id: Option<String>,
    #[serde(default, skip_serializing_if = "RequestTimeoutProfile::is_standard")]
    pub timeout_profile: RequestTimeoutProfile,
    pub params: Value,
}

impl ControlRequest {
    /// Creates a request for one backend command.
    pub fn new(
        request_id: impl Into<String>,
        origin: RequestOrigin,
        command: impl Into<String>,
        params: Value,
    ) -> Self {
        Self {
            request_id: request_id.into(),
            origin,
            command: command.into(),
            expected_project_id: None,
            timeout_profile: RequestTimeoutProfile::Standard,
            params,
        }
    }

    /// Adds the active Project precondition for a Project-bound command.
    pub fn with_expected_project_id(mut self, project_id: impl Into<String>) -> Self {
        self.expected_project_id = Some(project_id.into());
        self
    }

    /// Selects how long the client waits for this request's response.
    pub fn with_timeout_profile(mut self, timeout_profile: RequestTimeoutProfile) -> Self {
        self.timeout_profile = timeout_profile;
        self
    }

    /// Validates envelope fields before a backend is allowed to execute it.
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.request_id.trim().is_empty() {
            return Err(ProtocolError::new(
                ErrorCode::InvalidRequest,
                "requestId must not be empty",
            ));
        }
        if self.command.trim().is_empty() {
            return Err(ProtocolError::new(
                ErrorCode::InvalidRequest,
                "command must not be empty",
            ));
        }
        if self
            .expected_project_id
            .as_deref()
            .is_some_and(|project_id| project_id.trim().is_empty())
        {
            return Err(ProtocolError::new(
                ErrorCode::InvalidRequest,
                "expectedProjectId must not be empty",
            ));
        }
        Ok(())
    }
}

/// Result payload returned after a command succeeds.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct CommandResult {
    #[serde(rename = "type")]
    pub result_type: String,
    pub value: Value,
}

/// One response to one control request.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ControlResponse {
    pub request_id: String,
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sequence: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<CommandResult>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<ProtocolError>,
}

impl ControlResponse {
    /// Creates a successful response.
    pub fn success(request_id: impl Into<String>, sequence: u64, result: CommandResult) -> Self {
        Self {
            request_id: request_id.into(),
            ok: true,
            sequence: Some(sequence),
            result: Some(result),
            error: None,
        }
    }

    /// Creates a failed response.
    pub fn failure(
        request_id: impl Into<String>,
        sequence: Option<u64>,
        error: ProtocolError,
    ) -> Self {
        Self {
            request_id: request_id.into(),
            ok: false,
            sequence,
            result: None,
            error: Some(error),
        }
    }
}

/// The logical stream requested by a local control client.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(
    tag = "role",
    rename_all = "lowercase",
    rename_all_fields = "camelCase"
)]
pub enum ConnectionRole {
    /// A request/response stream.
    Command,
    /// A server-to-client Host event stream.
    Events,
    /// A server-to-client stream of the engine's final output.
    Output { silence_device: bool },
}

/// First message sent by a control client after opening a pipe.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HelloRequest {
    #[serde(rename = "type")]
    pub message_type: String,
    #[serde(flatten)]
    pub role: ConnectionRole,
}

impl HelloRequest {
    /// Creates the protocol handshake request.
    pub fn new() -> Self {
        Self::command()
    }

    /// Creates a command connection handshake.
    pub fn command() -> Self {
        Self {
            message_type: "hello".into(),
            role: ConnectionRole::Command,
        }
    }

    /// Creates an event connection handshake.
    pub fn events() -> Self {
        Self {
            message_type: "hello".into(),
            role: ConnectionRole::Events,
        }
    }

    /// Creates an output connection handshake.
    pub fn output(silence_device: bool) -> Self {
        Self {
            message_type: "hello".into(),
            role: ConnectionRole::Output { silence_device },
        }
    }
}

impl Default for HelloRequest {
    fn default() -> Self {
        Self::new()
    }
}

/// Handshake response identifying the live Host instance.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HelloResponse {
    #[serde(rename = "type")]
    pub message_type: String,
    pub instance_id: String,
    pub pid: u32,
}

impl HelloResponse {
    /// Creates the server side handshake response.
    pub fn new(instance_id: impl Into<String>, pid: u32) -> Self {
        Self {
            message_type: "hello".into(),
            instance_id: instance_id.into(),
            pid,
        }
    }
}

/// One Host event sent on an event connection.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostEventFrame {
    /// Stable event name shared by Host and Desktop shells.
    pub event: String,
    /// Event-specific payload owned by the Runtime boundary.
    pub payload: Value,
}

impl HostEventFrame {
    /// Creates one event frame without introducing Runtime types here.
    pub fn new(event: impl Into<String>, payload: Value) -> Self {
        Self {
            event: event.into(),
            payload,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_envelope_fields_are_rejected() {
        let request = ControlRequest {
            request_id: String::new(),
            origin: RequestOrigin::Agent,
            command: String::new(),
            expected_project_id: None,
            timeout_profile: RequestTimeoutProfile::Standard,
            params: Value::Null,
        };

        assert_eq!(
            request.validate().unwrap_err().code,
            ErrorCode::InvalidRequest
        );

        let unknown_envelope_field = serde_json::json!({
            "requestId": "request:1",
            "command": "session.get",
            "unknownEnvelopeField": true,
            "params": {},
        });
        let error = serde_json::from_value::<ControlRequest>(unknown_envelope_field).unwrap_err();
        assert!(error.to_string().contains("unknown field"));
    }

    #[test]
    fn a_request_without_origin_is_rejected() {
        let request = serde_json::json!({
            "requestId": "request:1",
            "command": "session.get",
            "params": {},
        });

        let error = serde_json::from_value::<ControlRequest>(request).unwrap_err();

        assert!(error.to_string().contains("missing field `origin`"));
    }

    #[test]
    fn a_conflict_carries_the_machine_readable_state_the_client_must_adopt() {
        let revision = ProtocolError::conflict(18, 20);
        assert_eq!(revision.code, ErrorCode::Conflict);
        assert_eq!(revision.details.unwrap()["currentSequence"], 20);

        let project = ProtocolError::project_conflict("project:a", "project:b");
        assert_eq!(project.code, ErrorCode::Conflict);
        assert_eq!(project.details.unwrap()["currentProjectId"], "project:b");
    }

    #[test]
    fn timeout_profiles_round_trip_and_standard_omits_the_wire_field() {
        let standard = ControlRequest::new(
            "request:1",
            RequestOrigin::Agent,
            "session.get",
            Value::Null,
        );
        let encoded = serde_json::to_value(&standard).unwrap();
        assert!(encoded.get("timeoutProfile").is_none());
        let decoded: ControlRequest = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded.timeout_profile, RequestTimeoutProfile::Standard);
        assert_eq!(
            RequestTimeoutProfile::Standard.deadline(),
            Duration::from_secs(60)
        );

        let extended = standard.with_timeout_profile(RequestTimeoutProfile::ExtendedPluginIo);
        let encoded = serde_json::to_value(&extended).unwrap();
        assert_eq!(encoded["timeoutProfile"], "extendedPluginIo");
        let decoded: ControlRequest = serde_json::from_value(encoded).unwrap();
        assert_eq!(
            decoded.timeout_profile,
            RequestTimeoutProfile::ExtendedPluginIo
        );
        assert_eq!(
            RequestTimeoutProfile::ExtendedPluginIo.deadline(),
            Duration::from_secs(180)
        );
    }
}
