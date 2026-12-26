//! File watching for the active Project's linked Score YAML.

use super::HostState;
use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
use riffra_api::output::{ScoreDiagnostic, ScoreSyncState, ScoreSyncStatus};
use riffra_control::ProtocolError;
use riffra_core::{CanonicalState, CommitSource, Origin};
use riffra_host::open_project::{ProjectWriter, ScoreLinkView};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, TryLockError, Weak};
use std::time::{Duration, Instant};

const SETTLE_TIME: Duration = Duration::from_millis(100);
const BUSY_RETRY: Duration = Duration::from_millis(200);
const POLL_INTERVAL: Duration = Duration::from_secs(1);
const IDLE_WAIT: Duration = Duration::from_secs(60);

enum WatchSignal {
    File(notify::Result<Event>),
    StateChanged,
    Shutdown,
    #[cfg(test)]
    Sync(Sender<()>),
}

#[derive(Clone)]
pub(super) struct ScoreWatchHandle {
    sender: Sender<WatchSignal>,
}

impl ScoreWatchHandle {
    pub(super) fn state_changed(&self) {
        if self.sender.send(WatchSignal::StateChanged).is_err() {
            tracing::warn!("Score watcher control channel is closed");
        }
    }
}

impl HostState {
    pub(super) fn notify_score_watch(&self) {
        if self
            .lifecycle
            .shutting_down
            .load(std::sync::atomic::Ordering::Acquire)
        {
            return;
        }
        let handle = self
            .score_watch_handle
            .lock()
            .expect("Score watcher handle lock was poisoned")
            .clone();
        if let Some(handle) = handle {
            handle.state_changed();
        }
    }
}

struct Pending {
    project_id: String,
    path: String,
    yaml: String,
}

impl Pending {
    fn is(&self, project_id: &str, path: &str, yaml: &str) -> bool {
        self.project_id == project_id && self.path == path && self.yaml == yaml
    }
}

/// What the watcher concludes from the linked Project and its Score file.
#[derive(Debug, PartialEq, Eq)]
enum Verdict {
    Unlinked,
    Failed,
    Synced,
    Unreflected,
    Held,
    Changed,
}

impl Verdict {
    fn state(&self) -> ScoreSyncState {
        match self {
            Self::Unlinked => ScoreSyncState::Unlinked,
            Self::Failed => ScoreSyncState::Failed,
            Self::Synced => ScoreSyncState::Synced,
            Self::Unreflected => ScoreSyncState::Unreflected,
            Self::Held => ScoreSyncState::Held,
            Self::Changed => ScoreSyncState::Reading,
        }
    }
}

/// Judges the Score file against the published state of the Project.
///
/// A file equal to the score base but seen while the status is still
/// `Failed` or `Reading` is `Changed`, so that the rebuild recomputes the
/// diagnostics the status lost.
fn judge(link: Option<&ScoreLinkView>, file: Option<&str>, current: ScoreSyncState) -> Verdict {
    let Some(link) = link else {
        return Verdict::Unlinked;
    };
    let Some(file) = file else {
        return Verdict::Failed;
    };
    let Some(base) = &link.base_yaml else {
        return Verdict::Held;
    };
    match (**base == *file, link.unreflected) {
        (true, true) => Verdict::Unreflected,
        (true, false) if matches!(current, ScoreSyncState::Failed | ScoreSyncState::Reading) => {
            Verdict::Changed
        }
        (true, false) => Verdict::Synced,
        (false, true) => Verdict::Held,
        (false, false) => Verdict::Changed,
    }
}

/// The linked Score file as it was last read.
#[derive(Default)]
struct WatchedFile {
    path: String,
    content: Option<String>,
}

impl WatchedFile {
    fn refresh(&mut self, path: &str) {
        let content = match std::fs::read_to_string(path) {
            Ok(content) => Some(content),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => {
                tracing::warn!(%error, path, "linked Score file could not be read");
                None
            }
        };
        self.path = path.to_owned();
        self.content = content;
    }

    fn content(&self, path: &str) -> Option<&str> {
        if self.path != path {
            return None;
        }
        self.content.as_deref()
    }

    fn clear(&mut self) {
        self.path.clear();
        self.content = None;
    }
}

struct NativeWatch {
    watcher: RecommendedWatcher,
    watched_dir: Option<PathBuf>,
}

impl NativeWatch {
    fn new(sender: Sender<WatchSignal>) -> notify::Result<Self> {
        let watcher = notify::recommended_watcher(move |event| {
            if sender.send(WatchSignal::File(event)).is_err() {
                tracing::debug!("Score watcher event receiver is closed");
            }
        })?;
        Ok(Self {
            watcher,
            watched_dir: None,
        })
    }

    fn set_target(&mut self, directory: Option<PathBuf>) -> bool {
        if self.watched_dir == directory {
            return true;
        }
        if let Some(old) = self.watched_dir.take()
            && let Err(error) = self.watcher.unwatch(&old)
        {
            tracing::warn!(%error, path = %old.display(), "linked Score directory could not be unwatched");
        }
        let Some(new) = directory else {
            return true;
        };
        match self.watcher.watch(&new, RecursiveMode::NonRecursive) {
            Ok(()) => {
                self.watched_dir = Some(new);
                true
            }
            Err(error) => {
                tracing::warn!(%error, path = %new.display(), "linked Score directory could not be watched");
                false
            }
        }
    }
}

enum EventBackend {
    Native(NativeWatch),
    Poll,
}

impl EventBackend {
    fn start(sender: Sender<WatchSignal>) -> Self {
        match NativeWatch::new(sender) {
            Ok(watcher) => Self::Native(watcher),
            Err(error) => {
                tracing::warn!(%error, "OS Score file watching could not be initialized; falling back to polling");
                Self::Poll
            }
        }
    }

    fn set_target(&mut self, directory: Option<PathBuf>) {
        let fallback = match self {
            Self::Native(watcher) => {
                if watcher.set_target(directory) {
                    false
                } else {
                    tracing::warn!(
                        "OS Score file watching could not watch the linked Score directory; falling back to polling"
                    );
                    true
                }
            }
            Self::Poll => false,
        };
        if fallback {
            *self = Self::Poll;
        }
    }

    fn polls(&self) -> bool {
        matches!(self, Self::Poll)
    }
}

/// Watches the one Score file the active Project links and applies changes.
pub(super) struct ScoreWatcher {
    thread: Mutex<Option<std::thread::JoinHandle<()>>>,
    sender: Sender<WatchSignal>,
    host: Weak<HostState>,
}

impl ScoreWatcher {
    pub(super) fn start(state: &Arc<HostState>) -> Option<Self> {
        let (sender, receiver) = mpsc::channel();
        let backend = EventBackend::start(sender.clone());
        let shared = Arc::downgrade(state);
        let thread = std::thread::Builder::new()
            .name("riffra-score-sync".into())
            .spawn(move || run(&shared, receiver, backend))
            .map_err(|error| tracing::warn!(%error, "Score watcher could not be started"))
            .ok()?;
        *state
            .score_watch_handle
            .lock()
            .expect("Score watcher handle lock was poisoned") = Some(ScoreWatchHandle {
            sender: sender.clone(),
        });
        Some(Self {
            thread: Mutex::new(Some(thread)),
            sender,
            host: Arc::downgrade(state),
        })
    }

    #[cfg(test)]
    fn synchronize(&self) {
        let (sender, receiver) = mpsc::channel();
        self.sender
            .send(WatchSignal::Sync(sender))
            .expect("Score watcher control channel is closed");
        receiver
            .recv_timeout(Duration::from_secs(10))
            .expect("Score watcher did not finish a synchronous evaluation");
    }

    pub(super) fn shutdown(&self) {
        let thread = self
            .thread
            .lock()
            .expect("Score watcher lock was poisoned")
            .take();
        let Some(thread) = thread else {
            return;
        };
        if self.sender.send(WatchSignal::Shutdown).is_err() {
            tracing::warn!("Score watcher control channel was closed before shutdown");
        }
        if thread.join().is_err() {
            tracing::warn!("Score watcher thread panicked");
        }
        if let Some(host) = self.host.upgrade() {
            *host
                .score_watch_handle
                .lock()
                .expect("Score watcher handle lock was poisoned") = None;
        }
    }
}

impl Drop for ScoreWatcher {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn earliest(current: Option<Instant>, candidate: Instant) -> Option<Instant> {
    Some(current.map_or(candidate, |current| current.min(candidate)))
}

fn watch_directory(path: &str) -> PathBuf {
    let path = Path::new(path);
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf()
}

fn same_file_name(left: &std::ffi::OsStr, right: &std::ffi::OsStr) -> bool {
    #[cfg(windows)]
    {
        left.to_string_lossy().to_lowercase() == right.to_string_lossy().to_lowercase()
    }
    #[cfg(not(windows))]
    {
        left == right
    }
}

fn event_touches(event: &Event, target: &str) -> bool {
    let Some(target_name) = Path::new(target).file_name() else {
        return false;
    };
    event.paths.iter().any(|path| {
        path.file_name()
            .is_some_and(|name| same_file_name(name, target_name))
    })
}

#[cfg(test)]
struct SyncAck(Sender<()>);

#[cfg(test)]
impl Drop for SyncAck {
    fn drop(&mut self) {
        let _ = self.0.send(());
    }
}

fn run(shared: &Weak<HostState>, receiver: Receiver<WatchSignal>, mut backend: EventBackend) {
    let mut pending: Option<Pending> = None;
    let mut failed: Option<Pending> = None;
    let mut watched = WatchedFile::default();
    let mut target: Option<String> = None;
    let mut dirty_since: Option<Instant> = None;
    let mut retry_at: Option<Instant> = None;
    let mut poll_at = Instant::now() + POLL_INTERVAL;
    let mut evaluate = true;
    let mut refresh_file = true;
    #[cfg(test)]
    let mut sync_ack: Option<Sender<()>> = None;

    loop {
        if !evaluate {
            let now = Instant::now();
            let mut deadline: Option<Instant> = None;
            if let Some(dirty) = dirty_since {
                deadline = earliest(deadline, dirty + SETTLE_TIME);
            }
            if let Some(retry) = retry_at {
                deadline = earliest(deadline, retry);
            }
            if backend.polls() {
                deadline = earliest(deadline, poll_at);
            }
            let wait = deadline
                .map(|deadline| deadline.saturating_duration_since(now))
                .unwrap_or(IDLE_WAIT);
            match receiver.recv_timeout(wait) {
                Ok(WatchSignal::Shutdown) => break,
                Ok(WatchSignal::StateChanged) => evaluate = true,
                #[cfg(test)]
                Ok(WatchSignal::Sync(ack)) => {
                    sync_ack = Some(ack);
                    evaluate = true;
                }
                Ok(WatchSignal::File(result)) => match result {
                    Ok(event) => {
                        if target
                            .as_deref()
                            .is_some_and(|target| event_touches(&event, target))
                        {
                            dirty_since = Some(Instant::now());
                        }
                    }
                    Err(error) => {
                        tracing::warn!(%error, "Score file watch reported an error");
                        dirty_since = Some(Instant::now());
                    }
                },
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
            let now = Instant::now();
            if dirty_since.is_some_and(|dirty| now >= dirty + SETTLE_TIME) {
                dirty_since = None;
                evaluate = true;
                refresh_file = true;
            }
            if dirty_since.is_none() {
                if retry_at.is_some_and(|retry| now >= retry) {
                    retry_at = None;
                    evaluate = true;
                }
                if backend.polls() && now >= poll_at {
                    poll_at = now + POLL_INTERVAL;
                    evaluate = true;
                    refresh_file = true;
                }
            }
            if !evaluate {
                continue;
            }
        }
        evaluate = false;
        #[cfg(test)]
        let _sync_ack = sync_ack.take().map(SyncAck);
        let mut refresh = std::mem::take(&mut refresh_file);
        let Some(state) = shared.upgrade() else {
            break;
        };
        if state
            .lifecycle
            .shutting_down
            .load(std::sync::atomic::Ordering::Acquire)
        {
            break;
        }
        let snapshot = state.project.read();
        let link = snapshot.score_link.as_ref();
        let next_target = link.map(|link| link.path.clone());
        if next_target != target {
            target = next_target;
            backend.set_target(target.as_deref().map(watch_directory));
            dirty_since = None;
            pending = None;
            failed = None;
            refresh = true;
        }
        if dirty_since.is_some() && !refresh {
            continue;
        }
        if refresh {
            if let Some(link) = link {
                watched.refresh(&link.path);
            } else {
                watched.clear();
            }
        }
        let file = link.and_then(|link| watched.content(&link.path));
        let current = state.score_sync_status();
        let verdict = judge(link, file, current.state);
        let (Verdict::Changed, Some(link), Some(yaml)) = (&verdict, link, file) else {
            pending = None;
            failed = None;
            let target_status = status_of(&snapshot.canonical, link, &verdict, &current);
            if target_status != current {
                if let Some(_writer) = lock_if_unchanged(&state, &snapshot, file, &verdict) {
                    state.set_score_sync(target_status);
                } else {
                    retry_at = Some(Instant::now() + BUSY_RETRY);
                }
            }
            continue;
        };
        let project_id = &snapshot.canonical.project_id;
        if failed
            .as_ref()
            .is_some_and(|item| item.is(project_id, &link.path, yaml))
        {
            continue;
        }
        if !pending
            .as_ref()
            .is_some_and(|item| item.is(project_id, &link.path, yaml))
        {
            let Some(_writer) = lock_if_unchanged(&state, &snapshot, file, &verdict) else {
                retry_at = Some(Instant::now() + BUSY_RETRY);
                continue;
            };
            pending = Some(Pending {
                project_id: project_id.clone(),
                path: link.path.clone(),
                yaml: yaml.to_owned(),
            });
            state.set_score_sync(status_of(
                &snapshot.canonical,
                Some(link),
                &verdict,
                &current,
            ));
        }
        if state
            .audio
            .query()
            .status()
            .is_ok_and(|status| status.recording.active || status.recording.processing)
        {
            retry_at = Some(Instant::now() + BUSY_RETRY);
            continue;
        }
        let _rebuild = match state.score_rebuild.try_lock() {
            Ok(rebuild) => rebuild,
            Err(TryLockError::WouldBlock) => {
                retry_at = Some(Instant::now() + BUSY_RETRY);
                continue;
            }
            Err(TryLockError::Poisoned(_)) => panic!("Score rebuild lock was poisoned"),
        };
        let Some(mut writer) = lock_if_unchanged(&state, &snapshot, file, &verdict) else {
            retry_at = Some(Instant::now() + BUSY_RETRY);
            continue;
        };
        let item = pending.take();
        if let Err(error) = super::project::synchronize_score(&state, &mut writer) {
            state.set_score_sync(failed_status(project_id, &link.path, diagnostics(&error)));
            failed = item;
        }
    }
}

/// Takes the Project's write lock if the verdict still holds under it.
///
/// The judgement made on the published state can be stale while another
/// command is writing, so it is made again once the lock is held.
fn lock_if_unchanged<'a>(
    state: &'a HostState,
    expected: &riffra_host::open_project::ProjectSnapshot,
    file: Option<&str>,
    verdict: &Verdict,
) -> Option<ProjectWriter<'a>> {
    let writer = state
        .project
        .try_write(CommitSource::new(Origin::ScoreFile, "score.rebuild"))?;
    let current = state.project.read();
    let same_project = current.canonical.project_id == expected.canonical.project_id;
    let same_sequence = current.canonical.sequence == expected.canonical.sequence;
    let same_path = current.score_link.as_ref().map(|link| link.path.as_str())
        == expected.score_link.as_ref().map(|link| link.path.as_str());
    if !same_project || !same_sequence || !same_path {
        return None;
    }
    let current_state = state.score_sync_status().state;
    (judge(current.score_link.as_ref(), file, current_state) == *verdict).then_some(writer)
}

/// Builds the status the verdict calls for.
fn status_of(
    canonical: &CanonicalState,
    link: Option<&ScoreLinkView>,
    verdict: &Verdict,
    current: &ScoreSyncStatus,
) -> ScoreSyncStatus {
    let project_id = canonical.project_id.clone();
    let Some(link) = link else {
        return ScoreSyncStatus {
            project_id,
            ..ScoreSyncStatus::default()
        };
    };
    if *verdict == Verdict::Failed {
        return failed_status(&canonical.project_id, &link.path, unreadable(&link.path));
    }
    let state = verdict.state();
    let same_link = matches!(
        current.state,
        ScoreSyncState::Synced | ScoreSyncState::Unreflected | ScoreSyncState::Held
    ) && current.project_id == project_id
        && current.path.as_deref() == Some(&link.path);
    ScoreSyncStatus {
        state,
        project_id,
        path: Some(link.path.clone()),
        sequence: Some(canonical.sequence),
        updated_at_ms: Some(canonical.session.updated_at_ms),
        diagnostics: if same_link && state != ScoreSyncState::Reading {
            current.diagnostics.clone()
        } else {
            Vec::new()
        },
    }
}

fn unreadable(path: &str) -> Vec<ScoreDiagnostic> {
    vec![ScoreDiagnostic {
        severity: riffra_api::output::ScoreDiagnosticSeverity::Error,
        path: String::new(),
        message: format!("the linked Score file could not be read: {path}"),
        line: 0,
        column: 0,
        detail: None,
    }]
}

fn failed_status(
    project_id: &str,
    path: &str,
    diagnostics: Vec<ScoreDiagnostic>,
) -> ScoreSyncStatus {
    ScoreSyncStatus {
        state: ScoreSyncState::Failed,
        project_id: project_id.into(),
        path: Some(path.into()),
        diagnostics,
        ..ScoreSyncStatus::default()
    }
}

fn diagnostics(error: &ProtocolError) -> Vec<ScoreDiagnostic> {
    let detail = error.details.clone().unwrap_or_default();
    vec![ScoreDiagnostic {
        severity: riffra_api::output::ScoreDiagnosticSeverity::Error,
        path: detail["path"].as_str().unwrap_or_default().to_owned(),
        message: error.message.clone(),
        line: detail["line"].as_u64().unwrap_or(0) as usize,
        column: detail["column"].as_u64().unwrap_or(0) as usize,
        detail: Some(detail),
    }]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::tests::{recv_timeout, try_recv};
    use riffra_control::{ControlRequest, RequestOrigin};
    use std::path::Path;

    fn score_yaml(first_degree: &str) -> String {
        format!(
            r#"{{
                "meta":{{"title":"Watched","bpm":120,"meter":"4/4","tuning":"12edo","gate":1}},
                "form":[{{"section":"verse","bars":1,"tonic":"C","scale":"ionian"}}],
                "instruments":{{"bass":{{"source":{{"vst3":{{"plugin":"Bass"}}}}}}}},
                "sections":{{"verse":{{"parts":{{"main":{{"instrument":"bass","phrase":"theme"}}}}}}}},
                "phrases":{{"theme":["{first_degree} - - - | 3 - - - | 5 - - - | 1' - - -"]}}
            }}"#
        )
    }

    fn warning_score_yaml() -> String {
        r#"{
            "meta":{"title":"Warnings","bpm":120,"meter":"4/4","tuning":"12edo","gate":1},
            "form":[{"section":"verse","bars":1,"tonic":"C","scale":"ionian"}],
            "instruments":{"bass":{"source":{"vst3":{"plugin":"Bass"}}}},
            "sections":{"verse":{"parts":{"main":{"instrument":"bass","phrase":"theme"}},"events":[{"kind":"dynamics","instrument":"bass","from":0,"to":100,"duration_quarters":4,"at":{"bar":1,"step":1}}]}},
            "phrases":{"theme":["1 - - - | 3 - - - | 5 - - - | 1' - - -"]}
        }"#
        .to_owned()
    }

    fn register_bass_plugin(root: &Path) {
        use riffra_api::output::{
            PluginEntry, PluginFormat, PluginRole, PluginScanState, ScanReport,
        };

        let plugin_path = root.join("Bass.vst3");
        std::fs::create_dir_all(&plugin_path).unwrap();
        riffra_catalog::plugins::catalog::save(
            root,
            &ScanReport {
                root: root.to_string_lossy().into_owned(),
                started_at_ms: 0,
                finished_at_ms: 0,
                plugins: vec![PluginEntry {
                    id: "bass".into(),
                    name: "Bass".into(),
                    vendor: None,
                    version: None,
                    identifier: Some("bass-class".into()),
                    format: PluginFormat::Vst3,
                    role: Some(PluginRole::Instrument),
                    path: plugin_path.to_string_lossy().into_owned(),
                    bundle: true,
                    modified_at_ms: None,
                    scan_state: PluginScanState::Validated,
                    realtime_warm_up_seconds: None,
                    plays_own_score: false,
                }],
                issues: Vec::new(),
            },
        )
        .unwrap();
    }

    fn linked_watch_state(
        root: &Path,
        score_path: &Path,
        yaml: &str,
    ) -> (Arc<HostState>, Vec<ScoreDiagnostic>) {
        linked_watch_state_with_link(root, score_path, None, yaml)
    }

    fn linked_watch_state_with_link(
        root: &Path,
        score_path: &Path,
        link_path: Option<&str>,
        yaml: &str,
    ) -> (Arc<HostState>, Vec<ScoreDiagnostic>) {
        std::fs::create_dir_all(score_path.parent().unwrap()).unwrap();
        std::fs::write(score_path, yaml).unwrap();
        register_bass_plugin(root);
        let library_db = riffra_host::LibraryDb::open(root).unwrap();
        let imported = riffra_score::score_yaml::import::import(
            &riffra_api::params::ProjectImportScoreParams {
                path: score_path.to_path_buf(),
                bindings: Default::default(),
            },
            &library_db,
            crate::test_support::empty_built_in_catalog(),
            Path::new("unused"),
            Path::new("unused"),
        )
        .unwrap();
        let diagnostics = imported.diagnostics.clone();
        let mut session = imported.session;
        if let Some(link_path) = link_path {
            session.score_source.as_mut().unwrap().path = Some(link_path.to_owned());
        }
        let state = HostState::for_test(
            root,
            session,
            riffra_engine::AudioSupervisor::offline("test"),
            true,
        );
        drop(
            state
                .project
                .write(crate::test_support::commit_source())
                .commit(|mut app| app.adopt_head_as_score_base())
                .unwrap(),
        );
        let canonical = state.project.read().canonical.clone();
        state.set_score_sync(super::super::state::score_sync_of(
            &canonical,
            diagnostics.clone(),
        ));
        (state, diagnostics)
    }

    fn wait_for_score_state(
        state: &HostState,
        expected: ScoreSyncState,
        minimum_sequence: Option<u64>,
    ) -> ScoreSyncStatus {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let status = state.score_sync_status();
            let sequence = state.project.read().canonical.sequence;
            if status.state == expected
                && minimum_sequence.is_none_or(|minimum| sequence >= minimum)
            {
                return status;
            }
            assert!(
                Instant::now() < deadline,
                "unexpected score status: {status:?}, sequence {sequence}"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn restoring_accepted_yaml_after_failure_recomputes_warnings() {
        let root = std::env::temp_dir().join(format!(
            "riffra-score-watch-{}",
            riffra_core::new_instance_id()
        ));
        let score_path = root.join("score.yaml");
        let yaml = warning_score_yaml();
        let (state, diagnostics) = linked_watch_state(&root, &score_path, &yaml);
        assert_eq!(diagnostics.len(), 2);
        assert!(diagnostics.iter().all(|diagnostic| diagnostic.severity
            == riffra_api::output::ScoreDiagnosticSeverity::Warning));
        let watcher = ScoreWatcher::start(&state).unwrap();
        std::fs::write(&score_path, "not: [valid").unwrap();
        let failed = wait_for_score_state(&state, ScoreSyncState::Failed, None);
        assert_eq!(
            failed.diagnostics[0].severity,
            riffra_api::output::ScoreDiagnosticSeverity::Error
        );
        std::fs::write(&score_path, yaml).unwrap();
        let restored = wait_for_score_state(&state, ScoreSyncState::Synced, None);
        assert_eq!(restored.diagnostics, diagnostics);
        watcher.shutdown();
        drop(state);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn file_change_starts_sync_within_settle_budget_and_shutdown_is_immediate() {
        let root = std::env::temp_dir().join(format!(
            "riffra-score-watch-timing-{}",
            riffra_core::new_instance_id()
        ));
        let score_path = root.join("score.yaml");
        let (state, _) = linked_watch_state(&root, &score_path, &score_yaml("1"));
        let watcher = ScoreWatcher::start(&state).unwrap();
        let subscription = state.subscribe_events().unwrap();
        while try_recv(&subscription).is_ok() {}
        let before = state.project.read().canonical.sequence;

        let saved_at = Instant::now();
        std::fs::write(&score_path, score_yaml("2")).unwrap();
        let started_at = loop {
            let frame = recv_timeout(&subscription, Duration::from_secs(5))
                .expect("score sync status event");
            if frame.event != "score-sync-status-changed" {
                continue;
            }
            let status: ScoreSyncStatus = serde_json::from_value(frame.payload.clone()).unwrap();
            if status.state == ScoreSyncState::Reading {
                break Instant::now();
            }
        };

        assert!(
            started_at.duration_since(saved_at) < Duration::from_millis(150),
            "sync started after {:?}",
            started_at.duration_since(saved_at)
        );
        wait_for_score_state(&state, ScoreSyncState::Synced, Some(before + 1));
        let shutdown_started = Instant::now();
        watcher.shutdown();
        assert!(
            shutdown_started.elapsed() < Duration::from_millis(50),
            "shutdown took {:?}",
            shutdown_started.elapsed()
        );
        drop(state);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn relative_link_paths_match_the_watched_file_name() {
        let relative_root = PathBuf::from(format!(
            ".riffra-score-watch-relative-{}",
            riffra_core::new_instance_id()
        ));
        let root = std::env::current_dir().unwrap().join(&relative_root);
        let score_path = root.join("score.yaml");
        let relative_link = relative_root.join("score.yaml");
        let (state, _) = linked_watch_state_with_link(
            &root,
            &score_path,
            Some(&relative_link.to_string_lossy()),
            &score_yaml("1"),
        );
        let watcher = ScoreWatcher::start(&state).unwrap();
        let before = state.project.read().canonical.sequence;

        std::fs::write(&score_path, score_yaml("2")).unwrap();
        wait_for_score_state(&state, ScoreSyncState::Synced, Some(before + 1));
        watcher.shutdown();
        drop(state);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn recording_holds_the_change_until_finalization_finishes() {
        let root = std::env::temp_dir().join(format!(
            "riffra-score-watch-recording-{}",
            riffra_core::new_instance_id()
        ));
        let score_path = root.join("score.yaml");
        let (state, _) = linked_watch_state(&root, &score_path, &score_yaml("1"));
        let watcher = ScoreWatcher::start(&state).unwrap();
        let before = state.project.read().canonical.sequence;
        state
            .audio
            .ephemeral()
            .begin_recording_finalization(Path::new("recordings/take-1"))
            .unwrap();

        std::fs::write(&score_path, score_yaml("2")).unwrap();
        wait_for_score_state(&state, ScoreSyncState::Reading, None);
        watcher.synchronize();
        assert_eq!(state.project.read().canonical.sequence, before);
        assert_eq!(state.score_sync_status().state, ScoreSyncState::Reading);

        state.audio.ephemeral().finish_recording_finalization();
        let synced = wait_for_score_state(&state, ScoreSyncState::Synced, Some(before + 1));
        assert_eq!(synced.sequence, Some(before + 1));
        assert_eq!(state.project.read().canonical.sequence, before + 1);
        watcher.shutdown();
        drop(state);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn switching_projects_rewatches_the_new_linked_score_file() {
        let root = std::env::temp_dir().join(format!(
            "riffra-score-watch-switch-{}",
            riffra_core::new_instance_id()
        ));
        let score_a = root.join("a/score.yaml");
        let yaml_a = score_yaml("1");
        let (state, _) = linked_watch_state(&root, &score_a, &yaml_a);
        let watcher = ScoreWatcher::start(&state).unwrap();
        let score_b = root.join("b/score.yaml");
        let project_b_id = {
            let mut session_b = state.project.read().canonical.session.clone();
            let source = session_b.score_source.as_mut().unwrap();
            source.path = Some(score_b.to_string_lossy().into_owned());
            source.yaml = yaml_a.into();
            state
                .project_store
                .create_from_session(
                    &session_b,
                    &riffra_core::WorkState::for_song(&session_b),
                    &CommitSource::new(Origin::ScoreFile, "score.link"),
                )
                .unwrap()
                .project_id
        };
        std::fs::create_dir_all(score_b.parent().unwrap()).unwrap();
        std::fs::write(&score_b, score_yaml("1")).unwrap();
        let current_project = state.project.read().canonical.project_id.clone();
        let response = state.dispatch_request(
            ControlRequest::new(
                "score-watch-switch",
                RequestOrigin::Agent,
                "project.open",
                serde_json::json!({"projectId": project_b_id}),
            )
            .with_expected_project_id(current_project),
        );
        assert!(response.ok, "{:?}", response.error);
        let switched_sequence = state.project.read().canonical.sequence;

        std::fs::write(&score_a, score_yaml("3")).unwrap();
        watcher.synchronize();
        assert_eq!(state.project.read().canonical.sequence, switched_sequence);
        let status = state.score_sync_status();
        assert_eq!(status.state, ScoreSyncState::Synced);
        assert_eq!(
            status.path.as_deref(),
            Some(score_b.to_string_lossy().as_ref())
        );

        std::fs::write(&score_b, score_yaml("2")).unwrap();
        wait_for_score_state(&state, ScoreSyncState::Synced, Some(switched_sequence + 1));
        assert_eq!(
            state.project.read().canonical.sequence,
            switched_sequence + 1
        );
        watcher.shutdown();
        drop(state);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn an_unwatchable_directory_degrades_to_polling() {
        // Arrange
        let root = std::env::temp_dir().join(format!(
            "riffra-score-watch-fallback-{}",
            riffra_core::new_instance_id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let (sender, _receiver) = mpsc::channel();
        let mut backend = EventBackend::start(sender);

        // Act
        backend.set_target(Some(root.join("missing")));

        // Assert
        assert!(backend.polls());
        let _ = std::fs::remove_dir_all(root);
    }

    fn link(base: Option<&str>, unreflected: bool) -> ScoreLinkView {
        ScoreLinkView {
            path: "score.yaml".into(),
            base_yaml: base.map(Into::into),
            unreflected,
        }
    }

    #[test]
    fn the_verdict_follows_the_file_the_score_base_and_the_unreflected_flag() {
        let verdict = |link: Option<ScoreLinkView>, file: Option<&str>, current| {
            judge(link.as_ref(), file, current)
        };
        let synced = ScoreSyncState::Synced;

        assert_eq!(verdict(None, Some("a"), synced), Verdict::Unlinked);
        assert_eq!(
            verdict(Some(link(Some("a"), false)), None, synced),
            Verdict::Failed
        );
        assert_eq!(
            verdict(Some(link(Some("a"), false)), Some("a"), synced),
            Verdict::Synced
        );
        assert_eq!(
            verdict(Some(link(Some("a"), true)), Some("a"), synced),
            Verdict::Unreflected
        );
        assert_eq!(
            verdict(Some(link(Some("a"), false)), Some("b"), synced),
            Verdict::Changed
        );
        assert_eq!(
            verdict(Some(link(Some("a"), true)), Some("b"), synced),
            Verdict::Held
        );
        assert_eq!(
            verdict(Some(link(None, false)), Some("a"), synced),
            Verdict::Held
        );
        assert_eq!(
            verdict(
                Some(link(Some("a"), false)),
                Some("a"),
                ScoreSyncState::Failed
            ),
            Verdict::Changed
        );
    }

    #[test]
    fn a_settled_status_keeps_its_diagnostics_for_the_same_link_only() {
        // Arrange
        let warning = ScoreDiagnostic {
            severity: riffra_api::output::ScoreDiagnosticSeverity::Warning,
            path: "mix.tracks.drums".into(),
            message: "additional gain lane".into(),
            line: 1,
            column: 2,
            detail: None,
        };
        let mut canonical =
            crate::test_support::app_core("project", riffra_core::CreativeSession::new(1), 7)
                .canonical_state();
        let current = ScoreSyncStatus {
            state: ScoreSyncState::Synced,
            project_id: "project".into(),
            path: Some("score.yaml".into()),
            sequence: Some(7),
            updated_at_ms: Some(1),
            diagnostics: vec![warning.clone()],
        };
        let held = link(Some("a"), true);

        // Act
        canonical.sequence = 8;
        let same = status_of(&canonical, Some(&held), &Verdict::Held, &current);
        canonical.project_id = "other-project".into();
        let other = status_of(&canonical, Some(&held), &Verdict::Held, &current);

        // Assert
        assert_eq!(same.state, ScoreSyncState::Held);
        assert_eq!(same.sequence, Some(8));
        assert_eq!(same.diagnostics, vec![warning]);
        assert!(other.diagnostics.is_empty());
    }
}
