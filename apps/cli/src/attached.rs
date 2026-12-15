use crate::interactive::with_input_line;
use riffra_control::{ControlResponse, LocalHostDiscovery, ProtocolError};
use riffra_runtime::api::client::{HostSessionClient, WaitedJob};
use riffra_runtime::api::{ControlCommand, compact_agent_response};
use std::time::Duration;

/// Client-only backend for commands owned by a running Riffra Host.
pub struct AttachedBackend {
    client: HostSessionClient,
}

impl AttachedBackend {
    /// Creates an attached backend from a Host selected by the caller.
    pub fn from_discovery(discovery: LocalHostDiscovery) -> Self {
        Self::from_client(HostSessionClient::from_discovery(discovery))
    }

    /// Creates an attached backend around a selected Host session client.
    pub fn from_client(client: HostSessionClient) -> Self {
        Self { client }
    }

    /// Sends one command and waits for its ordered response.
    ///
    /// A Project-bound command without `expected_project_id` is bound to the
    /// active Project of the Host.
    pub fn request(
        &self,
        request_id: String,
        command: ControlCommand,
        expected_project_id: Option<String>,
    ) -> Result<ControlResponse, ProtocolError> {
        self.client
            .dispatch_with_project_binding(request_id, command, expected_project_id)
    }

    /// Polls an existing background job until it reaches a terminal state.
    pub fn wait_for_job(
        &self,
        job_id: &str,
        timeout_ms: Option<u64>,
    ) -> Result<WaitedJob, ProtocolError> {
        self.client
            .wait_for_job(job_id, timeout_ms.map(Duration::from_millis))
    }

    /// Forwards JSON Lines from stdin as framed control requests.
    pub fn run_interactive(self) -> Result<(), String> {
        crate::interactive::run(
            std::io::stdin().lock(),
            std::io::stdout().lock(),
            |request, command, input_line| match self.request(
                request.request_id.clone(),
                command,
                request.expected_project_id,
            ) {
                Ok(response) => compact_agent_response(response),
                Err(error) => ControlResponse::failure(
                    request.request_id,
                    None,
                    with_input_line(error, input_line),
                ),
            },
        )
    }
}
