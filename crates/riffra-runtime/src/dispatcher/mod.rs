use crate::RuntimeBinaries;
use riffra_api::output::{ArrangementMutationResult, ArrangementProjectionOutcome, ProjectState};
use riffra_api::{
    CanonicalAccess, CanonicalCommand, CommandDecodeError, CommandScope, ControlCommand,
    ControlOutput, attach_input_value, json_pointer_segment,
};
use riffra_catalog::instrument::BuiltInInstrumentCatalog;
use riffra_control::{ControlRequest, ErrorCode, ProtocolError, RequestOrigin};
use riffra_core::application::{ApplicationMutation, CreatedEntityIds};
use riffra_core::ports::ProjectStorage;
use riffra_core::{ApplicationError, AssetId, CommitSource, CreativeSession, Origin};
use riffra_host::{DataRootLease, LibraryDb, ProjectStore};
use riffra_score::score_yaml::import::{resolve_bus, resolve_track};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

mod automation;
mod canonical;
mod clips;
mod device;
mod instrument;
mod music;
pub(crate) mod project;
mod scratch;
mod session;
mod track;

pub(crate) use canonical::revision_meta;
pub(crate) use device::{
    internal_effect_device, internal_effect_inspection, internal_effect_parameters,
    internal_parameter_at, internal_parameter_display,
};
pub(crate) use scratch::ScratchStorage;

/// Device inspection supplied by the live native audio runtime.
pub(crate) trait LiveDeviceInspector {
    fn inspect_device(
        &self,
        owner: &riffra_core::EffectOwner,
        device_id: &riffra_core::DeviceId,
    ) -> Result<riffra_api::output::DeviceInspection, String>;

    fn device_parameter_value_for_text(
        &self,
        owner: &riffra_core::EffectOwner,
        device_id: &riffra_core::DeviceId,
        parameter_id: &str,
        display: &str,
    ) -> Result<f64, String>;
}

/// Returns whether a read command holds the Project writer while it runs, because
/// it writes outside canonical state or reads the Project's revision files.
pub(crate) fn canonical_read_requires_project_writer(command: &CanonicalCommand) -> bool {
    matches!(
        command,
        CanonicalCommand::AssetImportMidi(_) | CanonicalCommand::HistoryDiff(_)
    )
}

/// Returns the commit source of the control request that carries `action`.
pub(crate) fn request_commit_source(origin: RequestOrigin, action: &str) -> CommitSource {
    CommitSource::new(
        match origin {
            RequestOrigin::Person => Origin::Person,
            RequestOrigin::Agent => Origin::Agent,
        },
        action,
    )
}

#[derive(Debug)]
pub enum DispatchError {
    InvalidRequest {
        message: String,
        details: Option<Value>,
    },
    CommandFailed(String),
    RuntimeUnavailable(String),
    Conflict {
        expected_sequence: u64,
        current_sequence: u64,
    },
    ProjectConflict {
        expected_project_id: String,
        current_project_id: String,
    },
}

impl fmt::Display for DispatchError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidRequest { message: error, .. }
            | Self::CommandFailed(error)
            | Self::RuntimeUnavailable(error) => formatter.write_str(error),
            Self::Conflict {
                expected_sequence,
                current_sequence,
            } => write!(
                formatter,
                "canonical state changed: expected sequence {expected_sequence}, current sequence {current_sequence}"
            ),
            Self::ProjectConflict {
                expected_project_id,
                current_project_id,
            } => write!(
                formatter,
                "active project changed: expected {expected_project_id}, current {current_project_id}"
            ),
        }
    }
}

impl DispatchError {
    pub fn protocol_error(&self) -> ProtocolError {
        match self {
            Self::InvalidRequest { message, details } => {
                let error = ProtocolError::new(ErrorCode::InvalidRequest, message);
                match details {
                    Some(details) => error.with_details(details.clone()),
                    None => error,
                }
            }
            Self::CommandFailed(message) => ProtocolError::new(ErrorCode::CommandFailed, message),
            Self::RuntimeUnavailable(message) => {
                ProtocolError::new(ErrorCode::RuntimeUnavailable, message)
            }
            Self::Conflict {
                expected_sequence,
                current_sequence,
            } => ProtocolError::conflict(*expected_sequence, *current_sequence),
            Self::ProjectConflict {
                expected_project_id,
                current_project_id,
            } => ProtocolError::project_conflict(expected_project_id, current_project_id),
        }
    }

    fn invalid_request(error: impl Into<String>) -> Self {
        Self::InvalidRequest {
            message: error.into(),
            details: None,
        }
    }

    fn invalid_request_with_details(error: impl Into<String>, details: Value) -> Self {
        Self::InvalidRequest {
            message: error.into(),
            details: Some(details),
        }
    }

    fn requires_live_host() -> Self {
        Self::RuntimeUnavailable("this command requires --attach to a running Riffra Host".into())
    }

    fn attach_input_value(mut self, command: &CanonicalCommand) -> Self {
        if let Self::InvalidRequest {
            details: Some(Value::Object(details)),
            ..
        } = &mut self
        {
            let wire = serde_json::to_value(command).expect("canonical commands serialize");
            attach_input_value(details, &wire["params"]);
        }
        self
    }

    fn with_batch_context(self, operation_index: usize, command: &str) -> Self {
        let cause = self.to_string();
        let details = match self {
            Self::InvalidRequest { details, .. } => details,
            _ => None,
        };
        let mut details = match details {
            Some(Value::Object(details)) => details,
            _ => serde_json::Map::new(),
        };
        if let Some(Value::String(path)) = details.get_mut("path")
            && path.starts_with('/')
            && !path.starts_with("/params/")
            && path != "/command"
        {
            *path = format!("/params{path}");
        }
        details.insert("operationIndex".into(), serde_json::json!(operation_index));
        details.insert("command".into(), Value::String(command.to_owned()));
        details.insert("cause".into(), Value::String(cause));
        Self::invalid_request_with_details("batch operation failed", Value::Object(details))
    }
}

impl From<String> for DispatchError {
    fn from(error: String) -> Self {
        Self::CommandFailed(error)
    }
}

impl From<&'static str> for DispatchError {
    fn from(error: &'static str) -> Self {
        Self::CommandFailed(error.into())
    }
}

impl From<CommandDecodeError> for DispatchError {
    fn from(error: CommandDecodeError) -> Self {
        let message = error.to_string();
        Self::invalid_request_with_details(message, error.details())
    }
}

impl From<ApplicationError> for DispatchError {
    fn from(error: ApplicationError) -> Self {
        match error {
            ApplicationError::Conflict {
                expected_sequence,
                current_sequence,
            } => Self::Conflict {
                expected_sequence,
                current_sequence,
            },
            ApplicationError::InvalidInput { location, message } => {
                let mut path = format!("/{}/{}", location.collection, location.index);
                if let Some(field) = location.field {
                    path.push('/');
                    path.push_str(&json_pointer_segment(&field));
                }
                Self::invalid_request_with_details(
                    format!("invalid command parameters: {message}"),
                    serde_json::json!({
                        "path": path,
                        "index": location.index,
                    }),
                )
            }
            error => Self::CommandFailed(error.to_string()),
        }
    }
}

enum CoreRef<'a> {
    Owned(Box<riffra_host::open_project::ProjectCell>),
    Borrowed(&'a riffra_host::open_project::ProjectCell),
}

impl CoreRef<'_> {
    fn cell(&self) -> &riffra_host::open_project::ProjectCell {
        match self {
            Self::Owned(project) => project,
            Self::Borrowed(project) => project,
        }
    }
}

enum ProjectStoreRef<'a> {
    Owned(ProjectStore),
    Borrowed(&'a ProjectStore),
}
impl ProjectStoreRef<'_> {
    fn as_ref(&self) -> &ProjectStore {
        match self {
            Self::Owned(store) => store,
            Self::Borrowed(store) => store,
        }
    }
}

/// Shared canonical command application used by Standalone and live Hosts.
pub struct HostDispatcher<'a> {
    _lease: Option<DataRootLease>,
    core: CoreRef<'a>,
    project_store: ProjectStoreRef<'a>,
    data_root: PathBuf,
    engine: PathBuf,
    sonalloy: PathBuf,
    built_in_instruments: Arc<BuiltInInstrumentCatalog>,
    showcase_resources_root: PathBuf,
    validate_plugin_roles: bool,
    audio: Option<&'a dyn LiveDeviceInspector>,
    sidechain_capability_override: Option<riffra_api::output::DeviceSidechainCapability>,
}

/// Standalone canonical editing entry point.
pub type Dispatcher = HostDispatcher<'static>;

/// Typed command output and its canonical revision.
#[derive(Debug)]
pub struct DispatchResult {
    pub output: ControlOutput,
    pub sequence: u64,
}

fn validate_dispatch_preconditions(
    scope: CommandScope,
    expected_project_id: Option<&str>,
    canonical: &riffra_core::CanonicalState,
) -> Result<(), DispatchError> {
    if let (CommandScope::Project { .. }, Some(expected_project_id)) = (scope, expected_project_id)
        && expected_project_id != canonical.project_id
    {
        return Err(DispatchError::ProjectConflict {
            expected_project_id: expected_project_id.to_owned(),
            current_project_id: canonical.project_id.clone(),
        });
    }
    Ok(())
}

impl HostDispatcher<'static> {
    /// Opens the standalone canonical editing dispatcher.
    pub fn open(
        data_root: PathBuf,
        built_in_instruments_root: PathBuf,
        showcase_resources_root: PathBuf,
    ) -> Result<Self, String> {
        let lease = DataRootLease::acquire(&data_root)
            .map_err(|error| format!("data root could not be opened: {error}"))?;
        let built_in_instruments =
            Arc::new(BuiltInInstrumentCatalog::load(built_in_instruments_root)?);
        let library_db = LibraryDb::open(&data_root)?;
        let project_store = ProjectStore::new(library_db);
        let initialized = project_store
            .initialize()
            .map_err(|error| error.to_string())?;
        let project = riffra_host::open_project::ProjectCell::new(
            riffra_host::open_project::OpenProject::initialized(initialized),
        );
        let binaries = RuntimeBinaries::beside_current_executable()?;
        Ok(Self {
            _lease: Some(lease),
            core: CoreRef::Owned(Box::new(project)),
            project_store: ProjectStoreRef::Owned(project_store),
            data_root,
            engine: binaries.engine,
            sonalloy: binaries.sonalloy,
            built_in_instruments,
            showcase_resources_root,
            validate_plugin_roles: false,
            audio: None,
            sidechain_capability_override: None,
        })
    }
}

impl<'a> HostDispatcher<'a> {
    pub(crate) fn with_audio(mut self, audio: &'a dyn LiveDeviceInspector) -> Self {
        self.audio = Some(audio);
        self
    }

    /// Validates and executes a standalone request.
    ///
    /// # Errors
    /// Returns an error for invalid requests, failed preconditions, or execution failure.
    pub fn dispatch_request(
        &self,
        request: ControlRequest,
    ) -> Result<DispatchResult, DispatchError> {
        request
            .validate()
            .map_err(|error| DispatchError::invalid_request(error.message))?;
        let mut params = request.params;
        resolve_score_names(
            &mut params,
            &self.core.cell().read().canonical.session.arrangement,
        );
        let command = ControlCommand::decode(&request.command, params)?;
        self.dispatch_checked(
            command,
            request.expected_project_id.as_deref(),
            request.origin,
        )
    }

    /// Executes a standalone command, which the command-line client sends as
    /// `Agent`.
    ///
    /// # Errors
    /// Returns an error for failed preconditions or execution failure.
    pub fn dispatch(&self, command: ControlCommand) -> Result<DispatchResult, DispatchError> {
        self.dispatch_request(command.into_request("dispatch", RequestOrigin::Agent))
    }

    fn dispatch_checked(
        &self,
        command: ControlCommand,
        expected_project_id: Option<&str>,
        origin: RequestOrigin,
    ) -> Result<DispatchResult, DispatchError> {
        let policy = command.policy();
        if matches!(command, ControlCommand::Runtime(_)) {
            return Err(DispatchError::requires_live_host());
        }
        let source = request_commit_source(origin, command.name());

        let command = match command {
            ControlCommand::Canonical(command)
                if command.access() == CanonicalAccess::Read
                    && !canonical_read_requires_project_writer(&command) =>
            {
                let snapshot = self.core.cell().read();
                validate_dispatch_preconditions(
                    policy.scope,
                    expected_project_id,
                    &snapshot.canonical,
                )?;
                return self.execute_read_canonical(command, &snapshot);
            }
            command => command,
        };

        let mut writer =
            (policy.scope != CommandScope::Host).then(|| self.core.cell().write(source.clone()));
        let snapshot = self.core.cell().read();
        let canonical = &snapshot.canonical;
        validate_dispatch_preconditions(policy.scope, expected_project_id, canonical)?;
        match command {
            ControlCommand::Canonical(command) if command.access() == CanonicalAccess::Read => {
                let snapshot = self.core.cell().read();
                self.execute_read_canonical(command, &snapshot)
            }
            ControlCommand::Canonical(command) => {
                let access = command.access();
                let (result, committed) = self.execute_canonical(
                    writer
                        .as_mut()
                        .expect("canonical mutation holds the writer"),
                    command,
                    access,
                    canonical,
                )?;
                self.publish_standalone(committed);
                Ok(result)
            }
            ControlCommand::Project(command) if policy.scope == CommandScope::Host => {
                self.execute_project_read(command, canonical)
            }
            ControlCommand::Project(command) => {
                let writer = writer.as_mut().ok_or_else(|| {
                    DispatchError::CommandFailed(
                        "the project mutation requires the Project writer".into(),
                    )
                })?;
                self.execute_project(writer, command, canonical)
            }
            ControlCommand::Runtime(_) => Err(DispatchError::requires_live_host()),
        }
    }

    pub(crate) fn borrowed(
        project: &'a riffra_host::open_project::ProjectCell,
        project_store: &'a ProjectStore,
        data_root: &'a Path,
        engine: &'a Path,
        sonalloy: &'a Path,
        built_in_instruments: &'a Arc<BuiltInInstrumentCatalog>,
        showcase_resources_root: &'a Path,
    ) -> Self {
        Self {
            _lease: None,
            core: CoreRef::Borrowed(project),
            project_store: ProjectStoreRef::Borrowed(project_store),
            data_root: data_root.to_path_buf(),
            engine: engine.to_path_buf(),
            sonalloy: sonalloy.to_path_buf(),
            built_in_instruments: Arc::clone(built_in_instruments),
            showcase_resources_root: showcase_resources_root.to_path_buf(),
            validate_plugin_roles: true,
            audio: None,
            sidechain_capability_override: None,
        }
    }

    pub(crate) fn execute_read_canonical(
        &self,
        command: CanonicalCommand,
        snapshot: &riffra_host::open_project::ProjectSnapshot,
    ) -> Result<DispatchResult, DispatchError> {
        let sequence = snapshot.canonical.sequence;
        let output = self.run_read_canonical(command, &snapshot.canonical, &snapshot.history)?;
        Ok(DispatchResult { output, sequence })
    }

    pub(crate) fn execute_canonical(
        &self,
        writer: &mut riffra_host::open_project::ProjectWriter<'_>,
        command: CanonicalCommand,
        access: CanonicalAccess,
        canonical: &riffra_core::CanonicalState,
    ) -> Result<(DispatchResult, riffra_host::open_project::Committed<()>), DispatchError> {
        let read_sequence = canonical.sequence;
        // Only a rejected edit needs the command's wire params to explain its input.
        let rejected = command.clone();
        let mut failure = None;
        let committed = writer
            .commit(|mut application| {
                self.run_canonical(&mut application, command, canonical)
                    .map_err(|error| {
                        let message = error.to_string();
                        failure = Some(error);
                        riffra_core::ApplicationError::InvalidCommand(message)
                    })
            })
            .map_err(|error| match failure {
                Some(failure) => failure.attach_input_value(&rejected),
                None => error.into(),
            })?;
        let output = committed.value;
        let sequence = match access {
            CanonicalAccess::Read => read_sequence,
            CanonicalAccess::Mutation { .. } => committed.snapshot.canonical.sequence,
        };
        Ok((
            DispatchResult { output, sequence },
            riffra_host::open_project::Committed {
                snapshot: committed.snapshot,
                value: (),
                previous_session: committed.previous_session,
            },
        ))
    }

    fn project_state(&self, project_id: &str) -> Result<ProjectState, DispatchError> {
        crate::projects::state(self.project_store.as_ref(), project_id)
            .map_err(DispatchError::CommandFailed)
    }

    fn library(&self) -> &LibraryDb {
        self.project_store.as_ref().library()
    }

    fn publish_standalone<T>(&self, committed: riffra_host::open_project::Committed<T>) {
        crate::library::index::refresh(
            self.library(),
            &committed.snapshot.canonical.project_id,
            &committed.snapshot.canonical.session,
            &committed.snapshot.canonical.work,
        );
    }

    fn edited<S: ProjectStorage + ?Sized>(
        &self,
        _session: Arc<CreativeSession>,
        application: &riffra_core::application::Application<'_, S>,
    ) -> Result<ControlOutput, DispatchError> {
        self.arrangement_mutation(BTreeMap::new(), application)
    }

    fn created<S: ProjectStorage + ?Sized>(
        &self,
        mutation: ApplicationMutation,
        application: &riffra_core::application::Application<'_, S>,
    ) -> Result<ControlOutput, DispatchError> {
        self.arrangement_mutation(mutation.created_entity_ids, application)
    }

    fn arrangement_mutation<S: ProjectStorage + ?Sized>(
        &self,
        created_entity_ids: CreatedEntityIds,
        application: &riffra_core::application::Application<'_, S>,
    ) -> Result<ControlOutput, DispatchError> {
        Ok(ControlOutput::ArrangementMutation(
            ArrangementMutationResult {
                canonical: crate::client_state::canonical_state(application.canonical_state()),
                projection: ArrangementProjectionOutcome::NotRequired,
                created_entity_ids,
            },
        ))
    }
}

/// Replaces the Score names of Tracks and Buses in wire params with their IDs.
///
/// Names that match nothing stay as they are, so the command reports them.
pub(crate) fn resolve_score_names(params: &mut Value, arrangement: &riffra_core::Arrangement) {
    match params {
        Value::Array(items) => {
            for item in items {
                resolve_score_names(item, arrangement);
            }
        }
        Value::Object(fields) => {
            let kind = fields
                .get("kind")
                .and_then(Value::as_str)
                .map(str::to_owned);
            for (key, value) in fields {
                let find = match (key.as_str(), kind.as_deref()) {
                    ("trackId" | "trackIds" | "sourceTrackId" | "sourceTrackIds", _)
                    | ("id", Some("track" | "trackSource")) => resolve_track,
                    ("busId" | "returnBusId", _) | ("id", Some("bus")) => resolve_bus,
                    _ => {
                        resolve_score_names(value, arrangement);
                        continue;
                    }
                };
                let names = match value {
                    Value::Array(names) => names.as_mut_slice(),
                    name => std::slice::from_mut(name),
                };
                for name in names {
                    if let Value::String(name) = name
                        && let Some(id) = find(arrangement, name)
                    {
                        *name = id.to_owned();
                    }
                }
            }
        }
        _ => {}
    }
}

/// Checks the active Project precondition of a Project-bound command.
pub(crate) fn validate_project_precondition(
    scope: CommandScope,
    expected_project_id: Option<&str>,
    current_project_id: &str,
) -> Result<(), ProtocolError> {
    if scope == CommandScope::Host {
        return Ok(());
    }
    let Some(expected_project_id) = expected_project_id else {
        return Err(ProtocolError::new(
            ErrorCode::InvalidRequest,
            "expectedProjectId is required for Project-bound commands",
        ));
    };
    if expected_project_id != current_project_id {
        return Err(ProtocolError::project_conflict(
            expected_project_id,
            current_project_id,
        ));
    }
    Ok(())
}

fn parse_asset_id(value: &str) -> Result<AssetId, DispatchError> {
    AssetId::from_normalized(value)
        .map_err(|error| DispatchError::invalid_request(format!("Asset id is invalid: {error}")))
}

#[cfg(test)]
mod tests {
    use super::{Dispatcher, HostDispatcher};
    use crate::test_support::{command, mutated_session, output_value};
    use riffra_api::{CanonicalAccess, CommandExecutor, ControlCommand};
    use riffra_control::{ControlRequest, ErrorCode, RequestOrigin};
    use riffra_core::now_ms;
    use serde_json::json;
    use std::fs;

    #[test]
    fn score_names_become_ids_wherever_a_command_references_a_track_or_bus() {
        // Arrange
        let mut arrangement = riffra_core::CreativeSession::new(1).arrangement;
        for id in ["score:track:riff", "score:track:lead:2", "own"] {
            arrangement.tracks.push(riffra_core::Track::instrument(
                id.try_into().unwrap(),
                "Name".into(),
            ));
        }
        for (id, kind) in [
            ("score:bus:group:drums", riffra_core::MixBusKind::Group),
            ("score:bus:return:cold", riffra_core::MixBusKind::Return),
        ] {
            arrangement.mixer.buses.push(riffra_core::MixBus {
                id: id.into(),
                name: "Name".into(),
                kind,
                gain_db: 0.0,
                pan: 0.0,
                pan_law: riffra_core::PanLaw::LinearBalance,
                effects: Vec::new(),
            });
        }
        let mut params = json!({
            "trackIds": ["riff", "lead:2", "own", "missing"],
            "returnBusId": "cold",
            "targets": [{"kind": "trackSource", "id": "riff"}, {"kind": "bus", "id": "drums"}],
            "tracks": [{"trackId": "score:track:riff", "gainDb": 1.0}],
            "range": {"kind": "section", "name": "riff"},
        });

        // Act
        super::resolve_score_names(&mut params, &arrangement);

        // Assert
        assert_eq!(
            params,
            json!({
                "trackIds": ["score:track:riff", "score:track:lead:2", "own", "missing"],
                "returnBusId": "score:bus:return:cold",
                "targets": [
                    {"kind": "trackSource", "id": "score:track:riff"},
                    {"kind": "bus", "id": "score:bus:group:drums"}
                ],
                "tracks": [{"trackId": "score:track:riff", "gainDb": 1.0}],
                "range": {"kind": "section", "name": "riff"},
            })
        );
    }

    fn open(label: &str) -> (Dispatcher, std::path::PathBuf) {
        let root = std::env::temp_dir().join(format!(
            "riffra-dispatcher-{label}-{}",
            riffra_core::new_instance_id()
        ));
        let dispatcher = Dispatcher::open(
            root.clone(),
            crate::test_support::prepare_built_in_resource_root(&root),
            root.clone(),
        )
        .unwrap();
        (dispatcher, root)
    }

    #[test]
    fn standalone_rejects_an_unlinked_score_rebuild_and_reports_canonical_sequence() {
        // Arrange
        let (dispatcher, root) = open("score-rebuild");
        let before = dispatcher
            .dispatch(command("session.get", json!({})))
            .unwrap();

        // Act
        let error = dispatcher
            .dispatch(command("project.rebuild-score", json!({})))
            .expect_err("an unlinked Project cannot rebuild a Score");

        // Assert
        assert!(error.to_string().contains("not linked to a Score"));
        let after = dispatcher
            .dispatch(command("session.get", json!({})))
            .unwrap();
        assert_eq!(after.sequence, before.sequence);
        assert!(!root.join("projects").read_dir().unwrap().next().is_none());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn reads_with_external_effects_still_require_project_serialization() {
        let ControlCommand::Canonical(import) =
            ControlCommand::decode("asset.import-midi", json!({"path":"song.mid"})).unwrap()
        else {
            panic!("MIDI import is a canonical command");
        };
        assert_eq!(import.access(), CanonicalAccess::Read);
        assert!(super::canonical_read_requires_project_writer(&import));

        let ControlCommand::Canonical(diff) =
            ControlCommand::decode("history.diff", json!({"from":"previous","to":"head"})).unwrap()
        else {
            panic!("history diff is a canonical command");
        };
        assert_eq!(diff.access(), CanonicalAccess::Read);
        assert!(super::canonical_read_requires_project_writer(&diff));

        let ControlCommand::Canonical(track_list) =
            ControlCommand::decode("track.list", json!({})).unwrap()
        else {
            panic!("Track list is a canonical command");
        };
        assert_eq!(track_list.access(), CanonicalAccess::Read);
        assert!(!super::canonical_read_requires_project_writer(&track_list));
    }

    #[test]
    fn standalone_rejects_every_runtime_command() {
        // Arrange
        let (dispatcher, root) = open("runtime-only");
        let device = json!({"owner": {"kind":"track","id":"track:1"}, "deviceId": "device:1"});
        let runtime_commands = [
            ("host.status", json!({})),
            ("host.info", json!({})),
            ("host.bootstrap", json!({})),
            ("host.shutdown", json!({})),
            ("audio.projection.get", json!({})),
            ("audio.projection.retry", json!({})),
            ("transport.play", json!({})),
            ("transport.stop", json!({})),
            ("transport.go-to-start", json!({})),
            ("transport.seek", json!({"tick": 0})),
            ("audio.master-gain.preview", json!({"gainDb": 0.0})),
            (
                "mixer.channel.preview",
                json!({"owner":{"kind":"track","id":"track:1"}, "gainDb": 0.0}),
            ),
            ("audio.status", json!({})),
            ("audio.diagnostics", json!({})),
            ("audio.probe", json!({})),
            (
                "audio.probe-channels",
                json!({"driver": "d", "inputDevice": "i", "outputDevice": "o"}),
            ),
            ("audio.recover", json!({})),
            ("audio.startup-retry", json!({})),
            ("audio.driver.get", json!({})),
            (
                "audio.driver.set",
                json!({"driver": "d", "inputDevice": null, "inputChannel": 0, "outputDevice": null, "sampleRate": null, "bufferSize": null}),
            ),
            ("audio.emergency-mute", json!({"muted": true})),
            ("audio.feedback-protection.reset", json!({})),
            ("audio.output-overload.reset", json!({})),
            ("asset.preview", json!({"assetId": "asset:1"})),
            ("asset.stop-preview", json!({})),
            ("instrument.preview", json!({"instrumentId": "builtin:1"})),
            ("instrument.preview.stop", json!({})),
            ("midi.listening.enable", json!({})),
            ("midi.listening.disable", json!({})),
            (
                "midi.send",
                json!({"trackId": "track:1", "bytes": [144, 60, 100]}),
            ),
            ("midi.target.set", json!({"trackId": null})),
            ("midi.panic", json!({"trackId": "track:1"})),
            ("plugin.catalog.list", json!({})),
            ("plugin.scan", json!({})),
            ("plugin.scan.start", json!({})),
            ("plugin.editor.open", device.clone()),
            ("device.inspect", device.clone()),
            ("device.parameter.list", device.clone()),
            (
                "device.parameter.get",
                json!({"owner":{"kind":"track","id":"track:1"}, "deviceId": "device:1", "parameterIndex": 0}),
            ),
            ("plugin.preset.list", device.clone()),
            ("plugin.preset.get", device.clone()),
            (
                "plugin.preset.set",
                json!({"owner":{"kind":"track","id":"track:1"}, "deviceId": "device:1", "presetIndex": 0}),
            ),
            ("plugin.state.get", device.clone()),
            (
                "plugin.state.set",
                json!({"owner":{"kind":"track","id":"track:1"}, "deviceId": "device:1", "state": {"schemaVersion": 2, "pluginIdentifier": "plugin-class", "pluginPath": "p.vst3", "parameterValues": []}}),
            ),
            ("plugin.state.inspect", device.clone()),
            (
                "plugin.state.read",
                json!({"owner":{"kind":"track","id":"track:1"}, "deviceId": "device:1", "path": "Plugin"}),
            ),
            (
                "plugin.state.patch",
                json!({"owner":{"kind":"track","id":"track:1"}, "deviceId": "device:1", "operations": [{"op": "set", "path": "Gain", "value": 0.5}]}),
            ),
            ("missing.list", json!({})),
            ("record.start", json!({})),
            ("record.stop", json!({})),
            ("record.status", json!({})),
            ("record.list", json!({})),
            ("record.rename", json!({"id": "take", "newName": "renamed"})),
            ("record.archive", json!({"id": "take"})),
            ("record.promote", json!({"id": "take"})),
            (
                "record.tag",
                json!({"id": "take", "tag": null, "note": null}),
            ),
            ("record.delete", json!({"id": "take"})),
            ("record.duplicates", json!({})),
            (
                "take.activate",
                json!({"sessionId": "session", "takeId": "take"}),
            ),
            ("take.place-separate-clip", json!({"takeId": "take"})),
            (
                "clip.audio.take-variant.set",
                json!({"clipId": "clip", "variant": "raw"}),
            ),
            ("take.comparison.start", json!({"takeId": "take"})),
            ("take.comparison.switch", json!({"variant": "raw"})),
            ("take.comparison.stop", json!({})),
            ("render.start", json!({})),
            ("job.get", json!({"id": "job"})),
            ("job.cancel", json!({"id": "job"})),
            ("analysis.inspect", json!({"path": "take.wav"})),
            ("asset.search", json!({"query": "kick"})),
            (
                "asset.update",
                json!({"id": "asset", "tag": null, "note": null}),
            ),
            ("asset.related", json!({"id": "asset"})),
            ("library.instrument.list", json!({})),
            (
                "library.instrument.favorite.set",
                json!({"instrumentId": "builtin:1", "favorite": true}),
            ),
            (
                "library.instrument.category.set",
                json!({"instrumentId": "builtin:1", "category": null}),
            ),
            (
                "library.instrument.tags.set",
                json!({"instrumentId": "builtin:1", "tags": []}),
            ),
            ("library.instrument.collection.list", json!({})),
            (
                "library.instrument.collection.create",
                json!({"name": "Set"}),
            ),
            (
                "library.instrument.collection.rename",
                json!({"id": 1, "name": "Set"}),
            ),
            ("library.instrument.collection.delete", json!({"id": 1})),
            (
                "library.instrument.collection.membership.set",
                json!({"collectionId": 1, "instrumentId": "builtin:1", "included": true}),
            ),
        ];

        for (name, params) in runtime_commands {
            // Act
            let executor = ControlCommand::decode(name, params.clone())
                .unwrap()
                .policy()
                .executor;
            let error = dispatcher
                .dispatch_request(ControlRequest::new(
                    name,
                    RequestOrigin::Agent,
                    name,
                    params,
                ))
                .unwrap_err()
                .protocol_error();

            // Assert
            assert_eq!(executor, CommandExecutor::Runtime, "{name}");
            assert_eq!(error.code, ErrorCode::RuntimeUnavailable, "{name}");
        }
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn master_gain_set_commits_canonical_settings() {
        // Arrange
        let (dispatcher, root) = open("master-gain");

        // Act
        let result = dispatcher
            .dispatch(command("audio.master-gain.set", json!({"gainDb": -6.0})))
            .unwrap();

        // Assert
        assert_eq!(mutated_session(&result).settings.master_db, -6.0);
        assert_eq!(result.sequence, 1);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn track_and_midi_note_edits_share_core_and_persist() {
        let (dispatcher, root) = open("persist");
        let track = dispatcher
            .dispatch(command(
                "track.add",
                json!({"name":"Keys","kind":"instrument"}),
            ))
            .unwrap();
        let track_id = mutated_session(&track).arrangement.tracks[0].id.clone();
        dispatcher
            .dispatch(command(
                "clip.midi.create",
                json!({"trackId":track_id,"startTick":0,"durationTicks":3840}),
            ))
            .unwrap();
        drop(dispatcher);

        let reopened = Dispatcher::open(
            root.clone(),
            crate::test_support::prepare_built_in_resource_root(&root),
            root.clone(),
        )
        .unwrap();
        let session = output_value(
            &reopened
                .dispatch(command("session.get", json!({})))
                .unwrap(),
        )["session"]
            .clone();
        assert_eq!(
            session["arrangement"]["midiClips"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn history_restore_adds_a_revision_and_drops_the_redo_side() {
        // Arrange
        let (dispatcher, root) = open("history");
        dispatcher
            .dispatch(command("track.add", json!({"name":"One","kind":"audio"})))
            .unwrap();
        dispatcher
            .dispatch(command("track.add", json!({"name":"Two","kind":"audio"})))
            .unwrap();
        dispatcher
            .dispatch(command("history.undo", json!({})))
            .unwrap();

        // Act
        let restored = dispatcher
            .dispatch(command("history.restore", json!({"revision": 1})))
            .unwrap();
        let listed = output_value(
            &dispatcher
                .dispatch(command("history.list", json!({})))
                .unwrap(),
        );
        let rejected = dispatcher.dispatch(command("history.restore", json!({"revision": 99})));

        // Assert
        assert_eq!(mutated_session(&restored).arrangement.tracks.len(), 0);
        let numbers: Vec<u64> = listed["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["number"].as_u64().unwrap())
            .collect();
        assert_eq!(numbers, [1, 2, 4]);
        assert_eq!(listed["head"].as_u64(), Some(4));
        assert!(listed["scoreBase"].is_null());
        assert!(rejected.is_err());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn invalid_command_does_not_change_current_session() {
        let (dispatcher, root) = open("invalid");
        let projects = output_value(
            &dispatcher
                .dispatch(command("project.list", json!({})))
                .unwrap(),
        );
        let project_id = projects["activeProjectId"].as_str().unwrap();
        let current = root.join("projects").join(project_id).join("history.json");
        let before = fs::read(&current).unwrap();
        assert!(
            dispatcher
                .dispatch(command("track.remove", json!({"trackId":"track:missing"})))
                .is_err()
        );
        assert_eq!(fs::read(current).unwrap(), before);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn borrowed_session_apply_enforces_plugin_roles() {
        let root = std::env::temp_dir().join(format!("riffra-dispatcher-batch-role-{}", now_ms()));
        let built_in_root = crate::test_support::prepare_built_in_resource_root(&root);
        let built_in_instruments = std::sync::Arc::new(
            riffra_catalog::instrument::BuiltInInstrumentCatalog::load(built_in_root).unwrap(),
        );
        let project_store =
            riffra_host::ProjectStore::new(riffra_host::LibraryDb::open(&root).unwrap());
        let initialized = project_store.initialize().unwrap();
        let project = riffra_host::open_project::ProjectCell::new(
            riffra_host::open_project::OpenProject::initialized(initialized),
        );
        let sonalloy = std::path::PathBuf::new();
        let engine = root.join("riffra-engine");
        let plugin_path = root.join("VST3/Synth.vst3");
        fs::create_dir_all(&plugin_path).unwrap();
        riffra_catalog::plugins::save(
            &root,
            &riffra_api::output::ScanReport {
                root: root.to_string_lossy().into_owned(),
                started_at_ms: 0,
                finished_at_ms: 0,
                plugins: vec![riffra_api::output::PluginEntry {
                    id: "vst3-synth".into(),
                    name: "Synth".into(),
                    vendor: None,
                    version: None,
                    identifier: None,
                    format: riffra_api::output::PluginFormat::Vst3,
                    role: Some(riffra_api::output::PluginRole::Instrument),
                    path: plugin_path.to_string_lossy().into_owned(),
                    bundle: true,
                    modified_at_ms: None,
                    scan_state: riffra_api::output::PluginScanState::Validated,
                    realtime_warm_up_seconds: None,
                    plays_own_score: false,
                }],
                issues: Vec::new(),
            },
        )
        .unwrap();
        let dispatcher = HostDispatcher::borrowed(
            &project,
            &project_store,
            &root,
            &engine,
            &sonalloy,
            &built_in_instruments,
            &root,
        );
        let execute = |name: &str, params: serde_json::Value| {
            let command = command(name, params);
            let CommandExecutor::Canonical { access } = command.policy().executor else {
                unreachable!("{name} is a canonical command");
            };
            let ControlCommand::Canonical(command) = command else {
                unreachable!("{name} is a canonical command");
            };
            let mut writer = project.write(crate::test_support::commit_source());
            let canonical = writer.project().core.canonical_state();
            dispatcher
                .execute_canonical(&mut writer, command, access, &canonical)
                .map(|(result, _)| result)
        };
        let track = execute("track.add", json!({"name":"Lead","kind":"instrument"})).unwrap();
        let track_id = mutated_session(&track).arrangement.tracks[0].id.clone();

        let error = execute(
            "session.apply",
            json!({"operations":[{"command":"effect.add","params":{"owner":{"kind":"track","id":track_id},"pluginPath":plugin_path.display().to_string()}}]}),
        )
        .unwrap_err();
        assert!(
            error.protocol_error().details.unwrap()["cause"]
                .as_str()
                .unwrap()
                .contains("role Instrument")
        );

        let _ = fs::remove_dir_all(root);
    }
}
