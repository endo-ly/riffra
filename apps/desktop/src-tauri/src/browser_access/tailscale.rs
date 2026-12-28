//! Running the `tailscale` CLI and reading its JSON output.

use super::failure::BrowserAccessFailure;
use super::web_process::WEB_PORT;
use crate::child_process::{hidden_command, terminate_child, wait_for_exit_within};
use serde::Deserialize;
use serde::de::IgnoredAny;
use std::collections::HashMap;
use std::io::Read;
use std::path::Path;
use std::process::{ExitStatus, Stdio};
use std::thread::{self, JoinHandle};
use std::time::Duration;

const TAILSCALE_TIMEOUT: Duration = Duration::from_secs(10);

fn web_proxy_url() -> String {
    format!("http://127.0.0.1:{WEB_PORT}")
}

/// The host name and Tailscale login used to publish browser access.
#[derive(Debug)]
pub(super) struct TailscaleDevice {
    pub(super) hostname: String,
    pub(super) login: String,
}

impl TailscaleDevice {
    /// The address browsers open for the publication port.
    pub(super) fn url(&self, port: u16) -> String {
        format!("https://{}:{port}", self.hostname)
    }

    /// Removes the host name and login name from text that may be logged.
    pub(super) fn redact(&self, text: &str) -> String {
        text.replace(&self.hostname, "<hostname>")
            .replace(&self.login, "<login>")
    }
}

/// Whether a Serve port is free, holds Riffra's publication, or is used by another service.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ServePort {
    Unused,
    Riffra,
    InUse,
}

/// Tailscale commands used by the browser access lifecycle.
pub(super) trait TailscaleOperations: Send + Sync {
    /// Reads the device identity and HTTPS availability from Tailscale.
    fn device(&self) -> Result<TailscaleDevice, BrowserAccessFailure>;
    /// Classifies the current Tailscale Serve configuration for `port`.
    fn serve_port(&self, hostname: &str, port: u16) -> Result<ServePort, BrowserAccessFailure>;
    /// Publishes the loopback web listener on `port`.
    fn publish(&self, port: u16) -> Result<(), BrowserAccessFailure>;
    /// Removes the Tailscale Serve configuration for `port`.
    fn withdraw(&self, port: u16) -> Result<(), BrowserAccessFailure>;
}

/// Runs the `tailscale` CLI.
pub(super) struct Tailscale;

impl TailscaleOperations for Tailscale {
    fn device(&self) -> Result<TailscaleDevice, BrowserAccessFailure> {
        let stdout = run_tailscale(&["status", "--json"]).map_err(command_failure)?;
        parse_status(&stdout)
    }

    fn serve_port(&self, hostname: &str, port: u16) -> Result<ServePort, BrowserAccessFailure> {
        let stdout = run_tailscale(&["serve", "status", "--json"]).map_err(command_failure)?;
        Ok(classify_serve_status(&stdout, hostname, port))
    }

    fn publish(&self, port: u16) -> Result<(), BrowserAccessFailure> {
        let https = format!("--https={port}");
        let proxy = web_proxy_url();
        match run_tailscale(&["serve", "--bg", &https, &proxy]) {
            Ok(_) => Ok(()),
            Err(TailscaleError::TimedOut { .. }) => Err(BrowserAccessFailure::PublishTimedOut),
            Err(error) => Err(command_failure(error)),
        }
    }

    fn withdraw(&self, port: u16) -> Result<(), BrowserAccessFailure> {
        let https = format!("--https={port}");
        run_tailscale(&["serve", &https, "off"])
            .map(|_| ())
            .map_err(command_failure)
    }
}

/// The part of `tailscale status --json` that is read. Tailscale writes an
/// empty collection as `null`.
#[derive(Deserialize)]
struct StatusResponse {
    #[serde(rename = "BackendState")]
    backend_state: String,
    #[serde(rename = "Self")]
    this: Option<SelfStatus>,
    #[serde(rename = "User")]
    users: Option<HashMap<String, UserStatus>>,
    #[serde(rename = "CertDomains")]
    cert_domains: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct SelfStatus {
    #[serde(rename = "DNSName")]
    dns_name: String,
    #[serde(rename = "UserID")]
    user_id: u64,
    #[serde(rename = "Tags")]
    tags: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct UserStatus {
    #[serde(rename = "LoginName")]
    login_name: String,
}

fn parse_status(json: &str) -> Result<TailscaleDevice, BrowserAccessFailure> {
    let status: StatusResponse = serde_json::from_str(json)
        .map_err(|error| invalid_status(format!("status output could not be read: {error}")))?;
    if status.backend_state != "Running" {
        return Err(BrowserAccessFailure::TailscaleNotConnected);
    }
    let this = status
        .this
        .ok_or_else(|| invalid_status("status output did not contain Self"))?;
    if this.tags.is_some_and(|tags| !tags.is_empty()) {
        return Err(BrowserAccessFailure::TaggedDevice);
    }
    let hostname = this.dns_name.strip_suffix('.').unwrap_or(&this.dns_name);
    if hostname.is_empty() {
        return Err(invalid_status("Self.DNSName is empty"));
    }
    let login = status
        .users
        .and_then(|mut users| users.remove(&this.user_id.to_string()))
        .map(|user| user.login_name)
        .ok_or_else(|| invalid_status("status output did not contain the login name"))?;
    let https_enabled = status
        .cert_domains
        .is_some_and(|domains| domains.iter().any(|domain| domain == hostname));
    if !https_enabled {
        return Err(BrowserAccessFailure::HttpsDisabled);
    }
    Ok(TailscaleDevice {
        hostname: hostname.to_owned(),
        login,
    })
}

#[derive(Deserialize)]
struct ServeStatus {
    #[serde(rename = "TCP", default)]
    tcp: HashMap<String, IgnoredAny>,
    #[serde(rename = "Web", default)]
    web: HashMap<String, WebEntry>,
    #[serde(rename = "AllowFunnel", default)]
    allow_funnel: HashMap<String, bool>,
}

#[derive(Deserialize)]
struct WebEntry {
    #[serde(rename = "Handlers", default)]
    handlers: HashMap<String, HandlerEntry>,
}

#[derive(Deserialize)]
struct HandlerEntry {
    #[serde(rename = "Proxy", default)]
    proxy: String,
}

fn classify_serve_status(json: &str, hostname: &str, port: u16) -> ServePort {
    let Ok(status) = serde_json::from_str::<ServeStatus>(json) else {
        return ServePort::InUse;
    };
    if !status.tcp.contains_key(&port.to_string()) {
        return ServePort::Unused;
    }
    let key = format!("{hostname}:{port}");
    let proxy = web_proxy_url();
    let only_proxies_riffra = status.web.get(&key).is_some_and(|entry| {
        entry.handlers.len() == 1
            && entry
                .handlers
                .get("/")
                .is_some_and(|handler| handler.proxy == proxy)
    });
    let funneled = status.allow_funnel.get(&key).copied().unwrap_or(false);
    if only_proxies_riffra && !funneled {
        ServePort::Riffra
    } else {
        ServePort::InUse
    }
}

fn invalid_status(reason: impl Into<String>) -> BrowserAccessFailure {
    BrowserAccessFailure::TailscaleFailed(reason.into())
}

fn command_failure(error: TailscaleError) -> BrowserAccessFailure {
    match error {
        TailscaleError::NotInstalled => BrowserAccessFailure::TailscaleNotInstalled,
        TailscaleError::TimedOut { stderr } => {
            failed_from_stderr(&stderr, "tailscale timed out".into())
        }
        TailscaleError::Failed { status, stderr } => {
            failed_from_stderr(&stderr, format!("tailscale exited with {status}"))
        }
        TailscaleError::Io(message) => BrowserAccessFailure::TailscaleFailed(message),
    }
}

fn failed_from_stderr(stderr: &str, fallback: String) -> BrowserAccessFailure {
    BrowserAccessFailure::TailscaleFailed(
        stderr
            .lines()
            .map(str::trim)
            .rfind(|line| !line.is_empty())
            .map_or(fallback, str::to_owned),
    )
}

enum TailscaleError {
    NotInstalled,
    TimedOut { stderr: String },
    Failed { status: ExitStatus, stderr: String },
    Io(String),
}

fn run_tailscale(args: &[&str]) -> Result<String, TailscaleError> {
    let mut command = hidden_command(Path::new("tailscale"));
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(TailscaleError::NotInstalled);
        }
        Err(error) => {
            return Err(TailscaleError::Io(format!(
                "tailscale could not be started: {error}"
            )));
        }
    };
    let stdout = child.stdout.take().expect("tailscale stdout is piped");
    let stderr = child.stderr.take().expect("tailscale stderr is piped");
    let stdout_reader = thread::spawn(move || read_pipe(stdout));
    let stderr_reader = thread::spawn(move || read_pipe(stderr));
    let waited = wait_for_exit_within(&mut child, TAILSCALE_TIMEOUT);
    if !matches!(waited, Ok(Some(_))) {
        terminate_child(&mut child);
    }
    let stdout = join_reader(stdout_reader);
    let stderr = join_reader(stderr_reader);
    match waited {
        Ok(Some(status)) if status.success() => Ok(stdout),
        Ok(Some(status)) => Err(TailscaleError::Failed { status, stderr }),
        Ok(None) => Err(TailscaleError::TimedOut { stderr }),
        Err(error) => Err(TailscaleError::Io(format!(
            "tailscale process status could not be read: {error}"
        ))),
    }
}

fn read_pipe(mut pipe: impl Read) -> String {
    let mut bytes = Vec::new();
    if let Err(error) = pipe.read_to_end(&mut bytes) {
        tracing::warn!(%error, "tailscale output could not be read");
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

fn join_reader(reader: JoinHandle<String>) -> String {
    match reader.join() {
        Ok(output) => output,
        Err(_) => {
            tracing::warn!("tailscale output reader panicked");
            String::new()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Map, Value, json};

    const HOSTNAME: &str = "studio.example.test";
    const TEST_PORT: u16 = 9447;

    fn serve_status(
        port: u16,
        proxy: &str,
        extra_handler: Option<(&str, &str)>,
        funnel: Option<bool>,
    ) -> String {
        let key = format!("{HOSTNAME}:{port}");
        let mut handlers = Map::new();
        handlers.insert("/".into(), json!({"Proxy": proxy}));
        if let Some((path, extra_proxy)) = extra_handler {
            handlers.insert(path.into(), json!({"Proxy": extra_proxy}));
        }
        let mut web = Map::new();
        web.insert(key.clone(), json!({"Handlers": handlers}));
        let mut tcp = Map::new();
        tcp.insert(port.to_string(), json!({"HTTPS": true}));
        let mut status = Map::new();
        status.insert("TCP".into(), Value::Object(tcp));
        status.insert("Web".into(), Value::Object(web));
        if let Some(funnel) = funnel {
            let mut allow_funnel = Map::new();
            allow_funnel.insert(key, json!(funnel));
            status.insert("AllowFunnel".into(), Value::Object(allow_funnel));
        }
        Value::Object(status).to_string()
    }

    fn status_json(backend: &str, tags: Value, cert_domains: Value) -> String {
        json!({
            "BackendState": backend,
            "Self": {
                "DNSName": format!("{HOSTNAME}."),
                "UserID": 42,
                "Tags": tags,
            },
            "User": {
                "42": {
                    "LoginName": "tester@example.test",
                },
            },
            "CertDomains": cert_domains,
        })
        .to_string()
    }

    #[test]
    fn serve_status_classifies_a_serve_port() {
        // Arrange
        let proxy = web_proxy_url();
        let cases = [
            (json!({}).to_string(), ServePort::Unused),
            (
                serve_status(TEST_PORT, &proxy, None, None),
                ServePort::Riffra,
            ),
            (
                serve_status(TEST_PORT, "http://127.0.0.1:4999", None, None),
                ServePort::InUse,
            ),
            (
                serve_status(TEST_PORT, &proxy, Some(("/api", proxy.as_str())), None),
                ServePort::InUse,
            ),
            (
                serve_status(TEST_PORT, &proxy, None, Some(true)),
                ServePort::InUse,
            ),
        ];

        // Act
        let classified = cases
            .iter()
            .map(|(json, _)| classify_serve_status(json, HOSTNAME, TEST_PORT))
            .collect::<Vec<_>>();

        // Assert
        assert_eq!(
            classified,
            cases
                .iter()
                .map(|(_, expected)| *expected)
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn status_json_reports_the_device_and_rejects_unavailable_states() {
        // Arrange
        let available = status_json("Running", Value::Null, json!([HOSTNAME]));
        let cases = [
            (
                json!({"BackendState": "NeedsLogin", "Self": null, "User": null, "CertDomains": null})
                    .to_string(),
                "Tailscale is not connected. Sign in to Tailscale, then try again.",
            ),
            (
                status_json("Running", json!(["tag:server"]), json!([HOSTNAME])),
                "This computer is a tagged Tailscale device and has no user to allow.",
            ),
            (
                status_json("Running", Value::Null, Value::Null),
                "Turn on HTTPS certificates in the Tailscale admin console, then try again.",
            ),
        ];

        // Act
        let device = parse_status(&available).unwrap();
        let messages = cases
            .iter()
            .map(|(json, _)| parse_status(json).unwrap_err().to_string())
            .collect::<Vec<_>>();

        // Assert
        assert_eq!(device.hostname, HOSTNAME);
        assert_eq!(device.login, "tester@example.test");
        for ((_, expected), actual) in cases.iter().zip(messages) {
            assert_eq!(actual, *expected);
        }
    }
}
