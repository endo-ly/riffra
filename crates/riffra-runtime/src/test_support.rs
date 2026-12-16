use riffra_catalog::instrument::BuiltInInstrumentCatalog;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

pub(crate) fn prepare_empty_built_in_resource_root(root: &Path) {
    fs::create_dir_all(root).unwrap();
    fs::write(
        root.join("manifest.json"),
        br#"{"sourceRelease":"vtest","presets":[]}"#,
    )
    .unwrap();
}

pub(crate) fn prepare_built_in_resource_root(root: &Path) -> PathBuf {
    prepare_empty_built_in_resource_root(root);
    root.to_path_buf()
}

pub(crate) fn empty_built_in_catalog() -> &'static BuiltInInstrumentCatalog {
    static CATALOG: OnceLock<BuiltInInstrumentCatalog> = OnceLock::new();
    CATALOG.get_or_init(|| {
        let root = std::env::temp_dir().join(format!(
            "riffra-runtime-empty-builtins-{}-{}",
            std::process::id(),
            riffra_core::new_instance_id()
        ));
        prepare_empty_built_in_resource_root(&root);
        BuiltInInstrumentCatalog::load(root).unwrap()
    })
}

/// Returns the commit source of an edit a test applies through a Project writer.
pub(crate) fn commit_source() -> riffra_core::CommitSource {
    riffra_core::CommitSource::new(riffra_core::Origin::Agent, "test")
}

/// Builds the canonical state of a test project with the default work state.
pub(crate) fn app_core(
    project_id: &str,
    session: riffra_core::CreativeSession,
    sequence: u64,
) -> riffra_core::AppCore {
    let work = riffra_core::WorkState::for_song(&session);
    riffra_core::AppCore::detached(project_id.into(), session, work, sequence)
}

/// Creates the files of a project that holds `session` and opens it at `sequence`.
pub(crate) fn open_project(
    root: &Path,
    project_id: &str,
    session: riffra_core::CreativeSession,
    sequence: u64,
) -> riffra_host::open_project::OpenProject {
    let files = riffra_host::ProjectFiles::new(root, project_id);
    let work = riffra_core::WorkState::for_song(&session);
    files.create(&commit_source(), &session, &work).unwrap();
    riffra_host::open_project::OpenProject {
        core: riffra_core::AppCore::open(project_id.into(), files.load().unwrap(), sequence),
        storage: files,
        recovered: false,
    }
}

/// Makes every later write of the Project's revisions fail.
pub(crate) fn break_revision_storage(root: &Path, project_id: &str) {
    let revisions = root.join("projects").join(project_id).join("revisions");
    fs::remove_dir_all(&revisions).unwrap();
    fs::write(revisions, "not a directory").unwrap();
}

/// Makes `session` the only Project of the data root at `root`, and the one
/// a Host opens.
pub(crate) fn prepare_active_project(root: &Path, session: &riffra_core::CreativeSession) {
    let store = riffra_host::ProjectStore::new(root);
    let work = riffra_core::WorkState::for_song(session);
    let summary = store
        .create_from_session(session, &work, &commit_source())
        .unwrap();
    store.write_workspace(&summary.project_id).unwrap();
}

/// Decodes a wire command, as a Host does for every request.
pub(crate) fn command(name: &str, params: serde_json::Value) -> riffra_api::ControlCommand {
    riffra_api::ControlCommand::decode(name, params).unwrap()
}

/// Returns the wire `type` of a dispatched result.
pub(crate) fn output_type(result: &crate::dispatcher::DispatchResult) -> String {
    serde_json::to_value(&result.output).unwrap()["type"]
        .as_str()
        .unwrap()
        .to_owned()
}

/// Returns the wire `value` of a dispatched result.
pub(crate) fn output_value(result: &crate::dispatcher::DispatchResult) -> serde_json::Value {
    serde_json::to_value(&result.output).unwrap()["value"].take()
}

/// Returns the canonical work state committed by a mutation result.
pub(crate) fn mutated_work(result: &crate::dispatcher::DispatchResult) -> riffra_core::WorkState {
    match &result.output {
        riffra_api::ControlOutput::ArrangementMutation(mutation) => mutation.canonical.work.clone(),
        output => panic!("expected an arrangement mutation, got {output:?}"),
    }
}

/// Returns the canonical session committed by a mutation result.
pub(crate) fn mutated_session(
    result: &crate::dispatcher::DispatchResult,
) -> riffra_core::CreativeSession {
    match &result.output {
        riffra_api::ControlOutput::ArrangementMutation(mutation) => {
            mutation.canonical.session.clone()
        }
        output => panic!("expected an arrangement mutation, got {output:?}"),
    }
}

/// A Host event sink that records every event for test assertions.
#[derive(Debug, Default)]
pub(crate) struct RecordingHostEventSink {
    events: std::sync::Mutex<Vec<crate::HostEvent>>,
}

impl RecordingHostEventSink {
    /// Returns a snapshot of events observed so far.
    pub(crate) fn events(&self) -> Vec<crate::HostEvent> {
        self.events
            .lock()
            .expect("host event sink lock poisoned")
            .clone()
    }
}

impl crate::HostEventSink for RecordingHostEventSink {
    fn emit(&self, event: crate::HostEvent) {
        self.events
            .lock()
            .expect("host event sink lock poisoned")
            .push(event);
    }
}
