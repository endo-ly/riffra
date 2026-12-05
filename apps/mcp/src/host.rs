//! Connection to one verified local Riffra Host.

use riffra_control::transport::TransportError;
use riffra_control::{
    ControlRequest, ControlResponse, ErrorCode, LocalHostClient, LocalHostClientError,
    LocalHostRegistry, ProtocolError, RequestOrigin,
};
use riffra_runtime::api::params::EmptyParams;
use riffra_runtime::api::{CommandScope, ControlCommand};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

/// The Host selected for this server process.
pub(crate) struct HostSelection {
    pub(crate) instance_id: String,
    data_root: PathBuf,
    client: LocalHostClient,
}

impl From<riffra_control::LocalHostDiscovery> for HostSelection {
    fn from(discovery: riffra_control::LocalHostDiscovery) -> Self {
        Self {
            instance_id: discovery.registration.instance_id,
            data_root: discovery.registration.data_root,
            client: discovery.client,
        }
    }
}

/// Discovers one running Host and selects it for this process.
///
/// Discovery verifies each registration with `host.status`, so a stale or
/// unrelated endpoint is never selected.
pub(crate) fn connect(requested: Option<&str>) -> Result<HostSelection, String> {
    select_host(discover()?, requested).map(HostSelection::from)
}

fn discover() -> Result<Vec<riffra_control::LocalHostDiscovery>, String> {
    LocalHostRegistry::current_user()
        .discover(|registration| {
            ControlRequest::new(
                format!("riffra-mcp-discovery-{}", registration.instance_id),
                RequestOrigin::Agent,
                "host.status",
                json!({}),
            )
        })
        .map_err(|error| format!("Riffra Host discovery failed: {error}"))
}

/// Finds the Host restarted on the exited Host's Data Root; one Data Root has one Host at a time.
fn successor(exited: &HostSelection) -> Result<HostSelection, String> {
    discover()?
        .into_iter()
        .find(|host| host.registration.data_root == exited.data_root)
        .map(HostSelection::from)
        .ok_or_else(|| {
            format!(
                "Riffra Host {} has exited and no Host is running on {}",
                exited.instance_id,
                exited.data_root.display()
            )
        })
}

fn select_host(
    mut hosts: Vec<riffra_control::LocalHostDiscovery>,
    requested: Option<&str>,
) -> Result<riffra_control::LocalHostDiscovery, String> {
    hosts.sort_by(|left, right| {
        left.registration
            .instance_id
            .cmp(&right.registration.instance_id)
    });
    let candidates = hosts
        .iter()
        .map(|host| host.registration.instance_id.clone())
        .collect::<Vec<_>>();
    match requested {
        Some(instance_id) => hosts
            .into_iter()
            .find(|host| host.registration.instance_id == instance_id)
            .ok_or_else(|| unavailable_message(Some(instance_id), &candidates)),
        None => match hosts.len() {
            1 => Ok(hosts.remove(0)),
            0 => Err(unavailable_message(None, &[])),
            _ => Err(format!(
                "more than one Riffra Host is running; choose one with --host <instance-id>\nrunning Host instances: {}",
                candidates.join(", ")
            )),
        },
    }
}

fn unavailable_message(requested: Option<&str>, candidates: &[String]) -> String {
    let mut message = match requested {
        Some(instance_id) => format!("Riffra Host {instance_id} is not running"),
        None => "no Riffra Host is running".to_owned(),
    };
    if candidates.is_empty() {
        message.push_str(
            "\nstart Riffra Desktop or `riffra --data-root <path> serve` before starting riffra-mcp",
        );
    } else {
        message.push_str(&format!(
            "\nrunning Host instances: {}",
            candidates.join(", ")
        ));
    }
    message
}

/// Sends Control Commands to the selected Host, following it across a restart on the same
/// Data Root.
pub(crate) struct HostBridge {
    host: Mutex<HostSelection>,
    next_request: AtomicU64,
}

impl HostBridge {
    pub(crate) fn new(selection: HostSelection) -> Self {
        Self {
            host: Mutex::new(selection),
            next_request: AtomicU64::new(1),
        }
    }

    /// Sends one decoded command, binding Project scope to the active Project
    /// when the caller did not supply an explicit precondition.
    pub(crate) fn request(
        &self,
        command: ControlCommand,
        expected_project_id: Option<String>,
    ) -> Result<ControlResponse, ProtocolError> {
        let expected_project_id = match (command.policy().scope, expected_project_id) {
            (_, Some(project_id)) => Some(project_id),
            (CommandScope::Project { .. }, None) => Some(self.active_project_id()?),
            (CommandScope::Host, None) => None,
        };
        let command_name = command.name().to_owned();
        let mut request = command.into_request(self.request_id(), RequestOrigin::Agent);
        request.expected_project_id = expected_project_id;
        tracing::debug!(
            command = command_name,
            request_id = request.request_id,
            "control request"
        );
        self.send(&request)
    }

    /// Resends to the successor only when the connection could not be opened, so the request
    /// was never delivered.
    fn send(&self, request: &ControlRequest) -> Result<ControlResponse, ProtocolError> {
        let (instance_id, client) = {
            let host = self.host.lock().expect("host selection lock was poisoned");
            (host.instance_id.clone(), host.client.clone())
        };
        match client.request(request) {
            Err(error) if host_exited(&error) => self
                .replace(&instance_id)?
                .request(request)
                .map_err(host_error),
            result => result.map_err(host_error),
        }
    }

    /// Moves to the successor of the exited Host unless a concurrent request already has.
    fn replace(&self, exited: &str) -> Result<LocalHostClient, ProtocolError> {
        let mut host = self.host.lock().expect("host selection lock was poisoned");
        if host.instance_id == exited {
            let next = successor(&host)
                .map_err(|message| ProtocolError::new(ErrorCode::HostUnavailable, message))?;
            tracing::info!(
                exited,
                instance_id = next.instance_id,
                "reconnected to the restarted Riffra Host"
            );
            *host = next;
        }
        Ok(host.client.clone())
    }

    fn active_project_id(&self) -> Result<String, ProtocolError> {
        let mut request = ControlCommand::from(riffra_runtime::api::ProjectCommand::ProjectList(
            EmptyParams {},
        ))
        .into_request(self.request_id(), RequestOrigin::Agent);
        request.expected_project_id = None;
        let response = self.send(&request)?;
        if !response.ok {
            return Err(response.error.unwrap_or_else(|| {
                ProtocolError::new(
                    ErrorCode::HostUnavailable,
                    "Host returned an invalid project.list failure",
                )
            }));
        }
        response
            .result
            .as_ref()
            .and_then(|result| result.value.get("activeProjectId"))
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| {
                ProtocolError::new(
                    ErrorCode::HostUnavailable,
                    "Host project.list response did not contain activeProjectId",
                )
            })
    }

    fn request_id(&self) -> String {
        format!(
            "riffra-mcp-{}-{}",
            std::process::id(),
            self.next_request.fetch_add(1, Ordering::Relaxed)
        )
    }
}

/// Whether the Host's endpoint no longer exists, which happens only after the Host exited.
fn host_exited(error: &LocalHostClientError) -> bool {
    matches!(
        error,
        LocalHostClientError::Transport(TransportError::Io(error))
            if matches!(
                error.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
            )
    )
}

fn host_error(error: LocalHostClientError) -> ProtocolError {
    match error {
        LocalHostClientError::InvalidRequest(message) => {
            ProtocolError::new(ErrorCode::InvalidRequest, message)
        }
        other => ProtocolError::new(ErrorCode::HostUnavailable, other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unavailable_message_names_the_requested_host_and_candidates() {
        // Act
        let message = unavailable_message(Some("host-b"), &["host-a".into(), "host-b".into()]);

        // Assert
        assert!(message.contains("host-b is not running"));
        assert!(message.contains("running Host instances: host-a, host-b"));
    }

    fn discovery(instance_id: &str) -> riffra_control::LocalHostDiscovery {
        let registration = riffra_control::LocalHostRegistration {
            instance_id: instance_id.into(),
            pid: std::process::id(),
            data_root: std::env::temp_dir(),
            endpoint: riffra_control::LocalControlEndpoint::WindowsNamedPipe {
                name: format!("test-{instance_id}"),
            },
            started_at_ms: 0,
        };
        let client = LocalHostClient::connect_registration(&registration);
        riffra_control::LocalHostDiscovery {
            registration,
            client,
        }
    }

    #[test]
    fn host_selection_requires_an_explicit_choice_when_several_are_running() {
        // Act
        let none = select_host(Vec::new(), None).unwrap_err();
        let one = select_host(vec![discovery("host-a")], None).unwrap();
        let several =
            select_host(vec![discovery("host-b"), discovery("host-a")], None).unwrap_err();
        let chosen = select_host(
            vec![discovery("host-b"), discovery("host-a")],
            Some("host-a"),
        )
        .unwrap();
        let missing = select_host(vec![discovery("host-a")], Some("host-b")).unwrap_err();

        // Assert
        assert!(none.contains("no Riffra Host is running"));
        assert_eq!(one.registration.instance_id, "host-a");
        assert!(several.contains("more than one Riffra Host is running"));
        assert!(several.contains("host-a, host-b"));
        assert_eq!(chosen.registration.instance_id, "host-a");
        assert!(missing.contains("host-b is not running"));
    }
}
