//! Client-side preparation shared by every Riffra client before a command crosses the Host boundary.
//!
//! Clients resolve relative paths against their own working directory, and read any
//! `<field>File` param as the JSON value of `<field>`. The Host only ever receives absolute
//! paths and inline values.

use super::output::{BackgroundJobStatus, ControlOutput, JobState};
use super::params::{BatchOperation, EmptyParams, IdParams};
use super::{CanonicalCommand, CommandScope, ControlCommand, ProjectCommand, RuntimeCommand};
use riffra_control::{
    ControlRequest, ControlResponse, ErrorCode, LocalHostClient, LocalHostClientError,
    LocalHostDiscovery, LocalHostEventStream, LocalHostOutputStream, LocalHostRegistry,
    ProtocolError, RequestOrigin,
};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

/// Suffix of a param whose value is the path of a JSON file holding the named field.
pub const FIELD_FILE_SUFFIX: &str = "File";

/// Time between polls while waiting for a background Job to finish.
pub const JOB_POLL_INTERVAL: Duration = Duration::from_millis(100);

/// Retry policy for discovering a running local Host.
#[derive(Clone, Copy, Debug)]
pub struct HostDiscoveryRetryPolicy {
    attempts: usize,
    interval: Duration,
}

impl HostDiscoveryRetryPolicy {
    /// Discovers once without retrying.
    pub const NONE: Self = Self {
        attempts: 1,
        interval: Duration::ZERO,
    };
    /// Retries discovery briefly while a Host is starting.
    pub const CLI: Self = Self {
        attempts: 3,
        interval: Duration::from_millis(100),
    };
}

/// A terminal Job response and whether it completed successfully.
pub struct WaitedJob {
    pub response: ControlResponse,
    pub completed: bool,
}

struct HostSession {
    instance_id: String,
    data_root: PathBuf,
    client: LocalHostClient,
}

/// Client bound to one local Host that binds Project commands to the active
/// Project and follows the Host across a restart on the same Data Root.
pub struct HostSessionClient {
    host: Mutex<HostSession>,
    next_request: AtomicU64,
    origin: RequestOrigin,
}

impl HostSessionClient {
    /// Creates a client for a discovered Host.
    pub fn from_discovery(discovery: LocalHostDiscovery, origin: RequestOrigin) -> Self {
        Self {
            host: Mutex::new(HostSession {
                instance_id: discovery.registration.instance_id,
                data_root: discovery.registration.data_root,
                client: discovery.client,
            }),
            next_request: AtomicU64::new(1),
            origin,
        }
    }

    /// Discovers and selects a running Host.
    ///
    /// # Errors
    /// Fails when discovery fails, several Hosts run without a choice, or the
    /// requested Host is not running.
    pub fn connect(
        requested: Option<&str>,
        retry_policy: HostDiscoveryRetryPolicy,
        origin: RequestOrigin,
    ) -> Result<Self, ProtocolError> {
        select_host(requested, retry_policy)
            .map(|discovery| Self::from_discovery(discovery, origin))
    }

    /// Opens one Host event stream, following a Host that exited on the same Data Root.
    ///
    /// # Errors
    /// Fails when the Host is unavailable or the event connection cannot be opened.
    pub fn open_event_stream(&self) -> Result<LocalHostEventStream, ProtocolError> {
        self.with_current_host(|client| client.open_event_stream())
    }

    /// Opens one Host output stream, following a Host that exited on the same Data Root.
    ///
    /// # Errors
    /// Fails when the Host is unavailable, the output connection cannot be
    /// opened, or the Host rejects the connection.
    pub fn open_output_stream(
        &self,
        silence_device: bool,
    ) -> Result<LocalHostOutputStream, ProtocolError> {
        self.with_current_host(|client| client.open_output_stream(silence_device))
    }

    /// Returns the selected Host instance identifier.
    pub fn instance_id(&self) -> String {
        self.host
            .lock()
            .map(|host| host.instance_id.clone())
            .unwrap_or_default()
    }

    /// Generates a unique request identifier for this client process.
    pub fn next_request_id(&self, prefix: &str) -> String {
        format!(
            "{prefix}-{}-{}",
            std::process::id(),
            self.next_request.fetch_add(1, Ordering::Relaxed)
        )
    }

    /// Dispatches a command, binding Project scope to the active Project when
    /// the caller did not supply an explicit precondition.
    ///
    /// # Errors
    /// Fails when the active Project cannot be read or the Host cannot be reached.
    pub fn dispatch_with_project_binding(
        &self,
        request_id: String,
        command: ControlCommand,
        expected_project_id: Option<String>,
    ) -> Result<ControlResponse, ProtocolError> {
        let expected_project_id = match (command.policy().scope, expected_project_id) {
            (_, Some(project_id)) => Some(project_id),
            (CommandScope::Project { .. }, None) => Some(self.active_project_id()?),
            (CommandScope::Host, None) => None,
        };
        let mut request = command.into_request(request_id, self.origin);
        request.expected_project_id = expected_project_id;
        self.send(&request)
    }

    /// Dispatches a command with a generated request identifier.
    ///
    /// # Errors
    /// Fails when the active Project cannot be read or the Host cannot be reached.
    pub fn request(
        &self,
        command: ControlCommand,
        expected_project_id: Option<String>,
    ) -> Result<ControlResponse, ProtocolError> {
        self.dispatch_with_project_binding(
            self.next_request_id("riffra-client"),
            command,
            expected_project_id,
        )
    }

    /// Polls a background Job until it reaches a terminal state or the timeout expires.
    ///
    /// # Errors
    /// Fails when the Job is missing, the Host request fails, or the timeout expires.
    pub fn wait_for_job(
        &self,
        job_id: &str,
        timeout: Option<Duration>,
    ) -> Result<WaitedJob, ProtocolError> {
        let deadline = timeout.map(|timeout| Instant::now() + timeout);
        loop {
            let response = self.request(
                RuntimeCommand::JobGet(IdParams {
                    id: job_id.to_owned(),
                })
                .into(),
                None,
            )?;
            if !response.ok {
                return Ok(WaitedJob {
                    response,
                    completed: false,
                });
            }
            let status = job_status_from_response(&response)?.ok_or_else(|| {
                ProtocolError::new(
                    ErrorCode::CommandFailed,
                    format!("background job was not found: {job_id}"),
                )
            })?;
            let state = status.state();
            if matches!(
                state,
                JobState::Cancelled | JobState::Completed | JobState::Failed
            ) {
                return Ok(WaitedJob {
                    response,
                    completed: state == JobState::Completed,
                });
            }
            if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                return Err(ProtocolError::new(
                    ErrorCode::CommandFailed,
                    format!("timed out waiting for background job: {job_id}"),
                ));
            }
            thread::sleep(JOB_POLL_INTERVAL);
        }
    }

    fn current(&self) -> Result<(String, LocalHostClient), ProtocolError> {
        let host = self.host.lock().map_err(|_| {
            ProtocolError::new(
                ErrorCode::HostUnavailable,
                "Host selection lock was poisoned",
            )
        })?;
        Ok((host.instance_id.clone(), host.client.clone()))
    }

    fn send(&self, request: &ControlRequest) -> Result<ControlResponse, ProtocolError> {
        self.with_current_host(|client| client.request(request))
    }

    fn with_current_host<T>(
        &self,
        operation: impl Fn(&LocalHostClient) -> Result<T, LocalHostClientError>,
    ) -> Result<T, ProtocolError> {
        let (instance_id, client) = self.current()?;
        match operation(&client) {
            Err(error) if host_exited(&error) => {
                let client = self.replace(&instance_id)?;
                operation(&client).map_err(host_error)
            }
            result => result.map_err(host_error),
        }
    }

    fn replace(&self, exited: &str) -> Result<LocalHostClient, ProtocolError> {
        let data_root = {
            let host = self.host.lock().map_err(|_| {
                ProtocolError::new(
                    ErrorCode::HostUnavailable,
                    "Host selection lock was poisoned",
                )
            })?;
            if host.instance_id != exited {
                return Ok(host.client.clone());
            }
            host.data_root.clone()
        };
        let next = discover_hosts(HostDiscoveryRetryPolicy::NONE)?
            .into_iter()
            .find(|host| host.registration.data_root == data_root)
            .ok_or_else(|| {
                ProtocolError::new(
                    ErrorCode::HostUnavailable,
                    format!(
                        "Riffra Host {exited} has exited and no Host is running on {0}\nstart Riffra Desktop or `riffra --data-root \"{0}\" serve`, then retry",
                        data_root.display()
                    ),
                )
            })?;
        let mut host = self.host.lock().map_err(|_| {
            ProtocolError::new(
                ErrorCode::HostUnavailable,
                "Host selection lock was poisoned",
            )
        })?;
        if host.instance_id == exited {
            tracing::info!(
                exited,
                instance_id = next.registration.instance_id,
                "reconnected to the restarted Riffra Host"
            );
            *host = HostSession {
                instance_id: next.registration.instance_id,
                data_root: next.registration.data_root,
                client: next.client,
            };
        }
        Ok(host.client.clone())
    }

    fn active_project_id(&self) -> Result<String, ProtocolError> {
        let mut request = ControlCommand::from(ProjectCommand::ProjectList(EmptyParams {}))
            .into_request(self.next_request_id("riffra-project-state"), self.origin);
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
}

/// Decodes the background Job status from a `job.get` response.
///
/// # Errors
/// Fails when the response has no result or its result is not a Job.
pub fn job_status_from_response(
    response: &ControlResponse,
) -> Result<Option<BackgroundJobStatus>, ProtocolError> {
    let result = response.result.clone().ok_or_else(|| {
        ProtocolError::new(
            ErrorCode::CommandFailed,
            "job.get response did not contain a result",
        )
    })?;
    match ControlOutput::try_from(result) {
        Ok(ControlOutput::Job(status)) => Ok(status),
        _ => Err(ProtocolError::new(
            ErrorCode::CommandFailed,
            "job.get response did not contain a background job",
        )),
    }
}

/// Discovers every running local Host, retrying according to `policy`.
///
/// # Errors
/// Fails when the registry cannot be queried after all attempts.
pub fn discover_hosts(
    policy: HostDiscoveryRetryPolicy,
) -> Result<Vec<LocalHostDiscovery>, ProtocolError> {
    let attempts = policy.attempts.max(1);
    let registry = LocalHostRegistry::current_user();
    let mut last_error = None;
    for attempt in 0..attempts {
        match registry.discover(|registration| {
            ControlCommand::from(RuntimeCommand::HostStatus(EmptyParams::default())).into_request(
                format!("discovery-{}", registration.instance_id),
                RequestOrigin::Agent,
            )
        }) {
            Ok(discovered) => return Ok(discovered),
            Err(error) => {
                last_error = Some(error);
                if attempt + 1 < attempts && !policy.interval.is_zero() {
                    thread::sleep(policy.interval);
                }
            }
        }
    }
    Err(ProtocolError::new(
        ErrorCode::HostUnavailable,
        format!(
            "Host discovery failed: {}",
            last_error
                .map(|error| error.to_string())
                .unwrap_or_else(|| "no attempt was made".into())
        ),
    ))
}

/// Discovers running Hosts and selects one.
///
/// # Errors
/// Fails when discovery fails, several Hosts run without a requested choice,
/// or the requested Host is not running.
pub fn select_host(
    requested: Option<&str>,
    policy: HostDiscoveryRetryPolicy,
) -> Result<LocalHostDiscovery, ProtocolError> {
    let mut hosts = discover_hosts(policy)?;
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
            .ok_or_else(|| {
                ProtocolError::new(
                    ErrorCode::HostUnavailable,
                    unavailable_host_message(Some(instance_id), &candidates),
                )
            }),
        None => match hosts.len() {
            1 => Ok(hosts.remove(0)),
            0 => Err(ProtocolError::new(
                ErrorCode::HostUnavailable,
                unavailable_host_message(None, &[]),
            )),
            _ => Err(ProtocolError::new(
                ErrorCode::HostUnavailable,
                format!(
                    "more than one Riffra Host is running; choose one with --host <instance-id>\nrunning Host instances: {}",
                    candidates.join(", ")
                ),
            )),
        },
    }
}

fn unavailable_host_message(requested: Option<&str>, candidates: &[String]) -> String {
    let mut message = match requested {
        Some(instance_id) => format!("Riffra Host {instance_id} is not running"),
        None => "no Riffra Host is running".to_owned(),
    };
    if candidates.is_empty() {
        message.push_str("\nstart Riffra Desktop or `riffra --data-root <path> serve` first");
    } else {
        message.push_str(&format!(
            "\nrunning Host instances: {}",
            candidates.join(", ")
        ));
    }
    message
}

/// Whether the Host's endpoint no longer exists, which happens only after the Host exited.
fn host_exited(error: &LocalHostClientError) -> bool {
    matches!(
        error,
        LocalHostClientError::Transport(riffra_control::transport::TransportError::Io(error))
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
        LocalHostClientError::Protocol(error) => error,
        other => ProtocolError::new(ErrorCode::HostUnavailable, other.to_string()),
    }
}

/// Decodes a client's command after reading field files and resolving relative paths.
pub fn decode_client_command(
    name: &str,
    mut params: Value,
) -> Result<ControlCommand, riffra_control::ProtocolError> {
    let invalid = |error: String| {
        riffra_control::ProtocolError::new(riffra_control::ErrorCode::InvalidRequest, error)
    };
    resolve_field_files(name, &mut params).map_err(invalid)?;
    let mut command = ControlCommand::decode(name, params)?;
    prepare_command(&mut command).map_err(invalid)?;
    Ok(command)
}

/// Replaces every `<field>File` param with the JSON value read from that file.
///
/// `session.apply` operations are resolved the same way, so a batch can reference files too.
pub fn resolve_field_files(command: &str, params: &mut Value) -> Result<(), String> {
    resolve_object_field_files(params)?;
    if command == "session.apply"
        && let Some(Value::Array(operations)) = params.get_mut("operations")
    {
        for (index, operation) in operations.iter_mut().enumerate() {
            if let Some(params) = operation.get_mut("params") {
                resolve_object_field_files(params)
                    .map_err(|error| format!("session apply operation {}: {error}", index + 1))?;
            }
        }
    }
    Ok(())
}

fn resolve_object_field_files(params: &mut Value) -> Result<(), String> {
    let Value::Object(params) = params else {
        return Ok(());
    };
    let file_fields = params
        .keys()
        .filter(|key| key.len() > FIELD_FILE_SUFFIX.len() && key.ends_with(FIELD_FILE_SUFFIX))
        .cloned()
        .collect::<Vec<_>>();
    for file_field in file_fields {
        let field = &file_field[..file_field.len() - FIELD_FILE_SUFFIX.len()];
        if params.contains_key(field) {
            return Err(format!("select exactly one of {field} or {file_field}"));
        }
        let path = match params.remove(&file_field) {
            Some(Value::String(path)) => path,
            _ => return Err(format!("{file_field} must be a path string")),
        };
        params.insert(field.to_owned(), read_json_file(Path::new(&path))?);
    }
    Ok(())
}

/// Reads one JSON value from a file named by a client.
pub fn read_json_file(path: &Path) -> Result<Value, String> {
    let encoded = std::fs::read_to_string(path)
        .map_err(|error| format!("{} could not be read: {error}", path.display()))?;
    serde_json::from_str(&encoded)
        .map_err(|error| format!("{} is not valid JSON: {error}", path.display()))
}

/// Resolves every relative path param against the client's working directory.
pub fn prepare_command(command: &mut ControlCommand) -> Result<(), String> {
    match command {
        ControlCommand::Canonical(command) => match command {
            CanonicalCommand::SessionApply(params) => {
                for (index, operation) in params.operations.iter_mut().enumerate() {
                    prepare_batch_operation(operation).map_err(|error| {
                        format!("session apply operation {}: {error}", index + 1)
                    })?;
                }
            }
            CanonicalCommand::AssetImportMidi(params) => resolve_path(&mut params.path)?,
            CanonicalCommand::InstrumentSave(params) => resolve_path(&mut params.definition_path)?,
            CanonicalCommand::InstrumentExport(params) => resolve_path(&mut params.output)?,
            CanonicalCommand::InstrumentTrackCreate(params) => {
                if let crate::params::InstrumentTrackSource::Vst3 { plugin_path } =
                    &mut params.source
                {
                    resolve_string(plugin_path)?;
                }
            }
            CanonicalCommand::InstrumentVst3Set(params) => {
                resolve_optional(&mut params.plugin_path)?
            }
            CanonicalCommand::EffectAdd(params) => resolve_optional(&mut params.plugin_path)?,
            CanonicalCommand::PluginStateImport(params) => {
                resolve_string(&mut params.state.plugin_path)?
            }
            CanonicalCommand::MissingRelink(params) => resolve_string(&mut params.new_path)?,
            CanonicalCommand::MissingReplacePlugin(params) => resolve_string(&mut params.new_path)?,
            CanonicalCommand::ScoreValidate(params) => {
                resolve_path(&mut params.path)?;
                for path in params.bindings.values_mut() {
                    resolve_path(path)?;
                }
            }
            CanonicalCommand::ScoreInspect(params) => {
                resolve_path(&mut params.path)?;
                for path in params.bindings.values_mut() {
                    resolve_path(path)?;
                }
            }
            _ => {}
        },
        ControlCommand::Project(command) => match command {
            ProjectCommand::ProjectImport(params) => resolve_path(&mut params.path)?,
            ProjectCommand::ProjectImportScore(params) => {
                resolve_path(&mut params.path)?;
                for path in params.bindings.values_mut() {
                    resolve_path(path)?;
                }
            }
            ProjectCommand::ProjectRebuildScore(params) => {
                if let Some(path) = &mut params.path {
                    resolve_path(path)?;
                }
                for path in params.bindings.values_mut() {
                    resolve_path(path)?;
                }
            }
            ProjectCommand::ProjectExport(params) => resolve_path(&mut params.output)?,
            ProjectCommand::ProjectExportScore(params) => resolve_path(&mut params.path)?,
            ProjectCommand::ProjectExportVisual(params) => resolve_path(&mut params.path)?,
            ProjectCommand::ProjectExportEvents(params) => resolve_path(&mut params.path)?,
            ProjectCommand::MusicExportMidi(params) => resolve_path(&mut params.output)?,
            _ => {}
        },
        ControlCommand::Runtime(command) => match command {
            RuntimeCommand::PluginScan(params) | RuntimeCommand::PluginScanStart(params) => {
                resolve_optional(&mut params.path)?
            }
            RuntimeCommand::PluginAuditionOpen(params) => resolve_string(&mut params.plugin_path)?,
            RuntimeCommand::PluginStateSet(params) => {
                resolve_string(&mut params.state.plugin_path)?
            }
            RuntimeCommand::AnalysisInspect(params) => resolve_optional(&mut params.path)?,
            RuntimeCommand::AnalysisMeasure(params) => {
                if let Some(paths) = &mut params.paths {
                    for path in paths {
                        resolve_string(path)?;
                    }
                }
            }
            RuntimeCommand::RenderStart(params) => {
                if let Some(options) = &mut params.options {
                    resolve_optional(&mut options.output_path)?;
                }
            }
            RuntimeCommand::RenderStems(params) => resolve_optional(&mut params.output_directory)?,
            RuntimeCommand::RenderRemix(params) => resolve_optional(&mut params.output_path)?,
            RuntimeCommand::RenderCapture(params) => {
                resolve_optional(&mut params.output_directory)?
            }
            RuntimeCommand::RenderExport(params) => resolve_string(&mut params.output_path)?,
            _ => {}
        },
    }
    Ok(())
}

fn prepare_batch_operation(operation: &mut BatchOperation) -> Result<(), String> {
    let params = &mut operation.params;
    match operation.command.as_str() {
        "instrument.vst3.set" | "effect.add" => resolve_field(params, "pluginPath")?,
        "plugin.state.import" => {
            if let Some(state) = params.get_mut("state") {
                resolve_field(state, "pluginPath")?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn resolve_field(params: &mut Value, field: &str) -> Result<(), String> {
    if let Some(Value::String(path)) = params.get_mut(field) {
        resolve_string(path)?;
    }
    Ok(())
}

fn resolve_optional(path: &mut Option<String>) -> Result<(), String> {
    if let Some(path) = path {
        resolve_string(path)?;
    }
    Ok(())
}

fn resolve_string(path: &mut String) -> Result<(), String> {
    *path = absolute(Path::new(path))?.to_string_lossy().into_owned();
    Ok(())
}

fn resolve_path(path: &mut PathBuf) -> Result<(), String> {
    *path = absolute(path)?;
    Ok(())
}

fn absolute(path: &Path) -> Result<PathBuf, String> {
    if path.is_absolute() {
        return Ok(path.to_owned());
    }
    std::path::absolute(path)
        .map_err(|error| format!("path {} could not be resolved: {error}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use riffra_control::RequestOrigin;
    use serde_json::json;

    #[test]
    fn no_command_param_is_named_like_a_field_file() {
        let mut generator = schemars::SchemaGenerator::default();
        let mut names = Vec::new();
        for command in crate::command_names() {
            let schema = crate::command_params_subschema(command, &mut generator).unwrap();
            collect_property_names(&schema.to_value(), &mut names);
        }
        collect_property_names(
            &Value::Object(generator.take_definitions(false)),
            &mut names,
        );

        let clashing = names
            .iter()
            .filter(|name| name.ends_with(FIELD_FILE_SUFFIX))
            .collect::<Vec<_>>();
        assert!(clashing.is_empty(), "{clashing:?}");
    }

    fn collect_property_names(value: &Value, names: &mut Vec<String>) {
        match value {
            Value::Object(object) => {
                if let Some(Value::Object(properties)) = object.get("properties") {
                    names.extend(properties.keys().cloned());
                }
                for value in object.values() {
                    collect_property_names(value, names);
                }
            }
            Value::Array(values) => {
                for value in values {
                    collect_property_names(value, names);
                }
            }
            _ => {}
        }
    }

    #[test]
    fn relative_paths_are_resolved_before_host_dispatch() {
        let working_dir = std::env::current_dir().unwrap();
        let cases = [
            (
                "instrument.save",
                json!({"definitionPath":"instruments/kabe.json"}),
                "/definitionPath",
                "instruments/kabe.json",
            ),
            (
                "project.export",
                json!({"output":"exports/song.riffra"}),
                "/output",
                "exports/song.riffra",
            ),
            (
                "music.export-midi",
                json!({"clipId":"clip:1","output":"exports/voice.mid"}),
                "/output",
                "exports/voice.mid",
            ),
            (
                "project.import-score",
                json!({"path":"song.yaml","bindings":{"lead":"instruments/lead.json"}}),
                "/bindings/lead",
                "instruments/lead.json",
            ),
            (
                "analysis.measure",
                json!({"paths":["renders/song.wav"],"ranges":[]}),
                "/paths/0",
                "renders/song.wav",
            ),
            (
                "render.start",
                json!({"options":{"outputPath":"renders/song.wav"}}),
                "/options/outputPath",
                "renders/song.wav",
            ),
            (
                "render.capture",
                json!({"targets":[{"kind":"master"}],"outputDirectory":"renders/captures"}),
                "/outputDirectory",
                "renders/captures",
            ),
        ];

        for (name, params, pointer, relative) in cases {
            let command = decode_client_command(name, params).unwrap();
            let request = command.into_request("test", RequestOrigin::Agent);

            assert_eq!(
                Path::new(request.params.pointer(pointer).unwrap().as_str().unwrap()),
                working_dir.join(relative),
                "{name}"
            );
        }
    }

    #[test]
    fn field_files_are_read_locally_and_frozen_in_the_request() {
        let state_file = PathBuf::from(format!(".riffra-test-state-{}.json", std::process::id()));
        let state = json!({"schemaVersion":2,"pluginIdentifier":"drums-class","pluginPath":"plugins/Drums.vst3","parameterValues":[0.25],"stateData":"a2l0"});
        std::fs::write(&state_file, state.to_string()).unwrap();
        let params = json!({"replace":true,"operations":[
            {"command":"track.add","params":{"name":"Drums","kind":"instrument"}},
            {"command":"instrument.vst3.set","params":{"trackName":"Drums","pluginPath":"plugins/Drums.vst3"}},
            {"command":"plugin.state.import","params":{"owner":{"kind":"track","name":"Drums"},"stateFile":state_file}}
        ]});

        let result = decode_client_command("session.apply", params);
        std::fs::remove_file(&state_file).unwrap();
        let request = result.unwrap().into_request("test", RequestOrigin::Agent);

        let operations = &request.params["operations"];
        let plugin_path = std::env::current_dir()
            .unwrap()
            .join("plugins")
            .join("Drums.vst3");
        assert_eq!(operations[1]["params"]["pluginPath"], json!(plugin_path));
        assert_eq!(
            operations[2]["params"]["state"]["pluginPath"],
            json!(plugin_path)
        );
        assert_eq!(operations[2]["params"]["state"]["stateData"], "a2l0");
        assert!(operations[2]["params"].get("stateFile").is_none());
        assert_eq!(operations[2]["params"]["owner"]["name"], "Drums");

        let notes_file = PathBuf::from(format!(".riffra-test-notes-{}.json", std::process::id()));
        std::fs::write(
            &notes_file,
            r#"[{"pitch":"C4","position":"1:1","duration":"1/4"}]"#,
        )
        .unwrap();
        let result = decode_client_command(
            "music.note.insert",
            json!({"clipId":"midi-clip:1","notesFile":notes_file}),
        );
        std::fs::remove_file(&notes_file).unwrap();
        let request = result.unwrap().into_request("test", RequestOrigin::Agent);
        assert_eq!(request.params["notes"][0]["pitch"], "C4");
        assert!(request.params.get("notesFile").is_none());

        let ambiguous = decode_client_command("session.apply", json!({"operations":[
            {"command":"plugin.state.import","params":{"owner":{"kind":"track","name":"Drums"},"state":state,"stateFile":state_file}}
        ]})).unwrap_err();
        assert!(
            ambiguous
                .message
                .contains("select exactly one of state or stateFile")
        );
    }
}
