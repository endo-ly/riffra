//! File watching for the active Project's linked Score and the files it reads.

use super::HostState;
use super::state::ReflectedScore;
use notify::event::{AccessKind, AccessMode, ModifyKind};
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use riffra_api::output::{ScoreDiagnostic, ScoreSyncState, ScoreSyncStatus};
use riffra_control::{ErrorCode, ProtocolError};
use riffra_core::{CanonicalState, CommitSource, Origin};
use riffra_host::open_project::{ProjectSnapshot, ProjectWriter, ScoreLinkView};
use riffra_score::score_yaml::inputs::ScoreInputs;
use std::collections::BTreeSet;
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

/// How the linked Project relates to its Score file and the files it reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Verdict {
    Unlinked,
    Failed,
    Synced,
    Unreflected,
    Held,
    Changed,
}

impl Verdict {
    /// Asks for a rebuild of a Score that matches while the status is still
    /// `Failed` or `Reading`, so that the diagnostics the status lost are
    /// computed again.
    fn restoring(self, status: ScoreSyncState) -> Self {
        if self == Self::Synced
            && matches!(status, ScoreSyncState::Failed | ScoreSyncState::Reading)
        {
            Self::Changed
        } else {
            self
        }
    }

    fn state(self) -> ScoreSyncState {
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

/// Judges the observed files against the published state of the Project.
///
/// `reflected` holds the files the score base was built from. Without them a
/// file besides the Score may have changed unnoticed, so the Score counts as
/// changed unless the Project has changes of its own to keep.
fn judge(
    link: Option<&ScoreLinkView>,
    reflected: Option<&ScoreInputs>,
    observed: &ScoreInputs,
) -> Verdict {
    let Some(link) = link else {
        return Verdict::Unlinked;
    };
    let path = Path::new(&link.path);
    if !observed.is_readable(path) {
        return Verdict::Failed;
    }
    let Some(base) = &link.base_yaml else {
        return Verdict::Held;
    };
    let changed = !observed.holds_text(path, base)
        || reflected.is_some_and(|reflected| !reflected.unchanged_in(observed));
    match (changed, link.unreflected) {
        (true, true) => Verdict::Held,
        (false, true) => Verdict::Unreflected,
        (true, false) => Verdict::Changed,
        (false, false) if reflected.is_none() => Verdict::Changed,
        (false, false) => Verdict::Synced,
    }
}

impl HostState {
    fn reflected_for(&self, snapshot: &ProjectSnapshot) -> Option<Arc<ReflectedScore>> {
        let link = snapshot.score_link.as_ref()?;
        self.reflected_score(&snapshot.canonical.project_id, &link.path)
    }

    /// Judges the linked Score by what its files hold now.
    pub(super) fn judge_score(&self, snapshot: &ProjectSnapshot) -> Verdict {
        let link = snapshot.score_link.as_ref();
        let reflected = self.reflected_for(snapshot);
        let inputs = reflected.as_ref().map(|reflected| &reflected.inputs);
        let unknown = ScoreInputs::default();
        let observed = inputs.unwrap_or(&unknown).observe(
            link.map(|link| Path::new(&link.path))
                .into_iter()
                .chain(inputs.into_iter().flat_map(ScoreInputs::paths)),
        );
        let verdict = judge(link, inputs, &observed);
        if verdict == Verdict::Synced
            && let Some(reflected) = &reflected
        {
            self.renew_reflected_score(reflected, observed);
        }
        verdict
    }
}

/// The files that decide whether the Project has its Score, as last observed.
#[derive(Default)]
struct WatchedFiles {
    /// Project and link the files belong to.
    link: Option<(String, String)>,
    reflected: Option<Arc<ReflectedScore>>,
    observed: ScoreInputs,
    targets: Vec<PathBuf>,
}

impl WatchedFiles {
    fn belong_to(&self, reflected: Option<&Arc<ReflectedScore>>) -> bool {
        self.reflected.as_ref().map(Arc::as_ptr) == reflected.map(Arc::as_ptr)
    }

    /// Observes the Score file, the files behind the score base, and those the
    /// last failed attempt read. Their folders are watched before the files are
    /// read, so a later write is either observed here or reported as an event.
    fn refresh(
        &mut self,
        backend: &mut EventBackend,
        reflected: Option<Arc<ReflectedScore>>,
        failed: Option<&ScoreInputs>,
    ) {
        let paths = self
            .link
            .iter()
            .map(|(_, path)| Path::new(path))
            .chain(
                reflected
                    .iter()
                    .flat_map(|reflected| reflected.inputs.paths()),
            )
            .chain(failed.into_iter().flat_map(ScoreInputs::paths))
            .collect::<BTreeSet<_>>();
        backend.set_targets(
            paths
                .iter()
                .filter_map(|path| watch_directory(path))
                .collect(),
        );
        self.targets = paths
            .iter()
            .map(|path| event_path(&absolute(path)))
            .collect();
        self.observed = self.observed.observe(paths);
        self.reflected = reflected;
    }
}

struct NativeWatch {
    watcher: RecommendedWatcher,
    watched_dirs: BTreeSet<PathBuf>,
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
            watched_dirs: BTreeSet::new(),
        })
    }

    fn set_targets(&mut self, directories: BTreeSet<PathBuf>) -> bool {
        for old in self.watched_dirs.difference(&directories) {
            if let Err(error) = self.watcher.unwatch(old) {
                tracing::warn!(%error, path = %old.display(), "linked Score directory could not be unwatched");
            }
        }
        for new in directories.difference(&self.watched_dirs) {
            if let Err(error) = self.watcher.watch(new, RecursiveMode::NonRecursive) {
                tracing::warn!(%error, path = %new.display(), "linked Score directory could not be watched");
                return false;
            }
        }
        self.watched_dirs = directories;
        true
    }

    /// Ends the watch of a folder that was removed or renamed, so that a folder
    /// taking its place is watched anew.
    fn drop_moved(&mut self, event: &Event) {
        if !matches!(
            event.kind,
            EventKind::Remove(_) | EventKind::Modify(ModifyKind::Name(_))
        ) {
            return;
        }
        let watcher = &mut self.watcher;
        self.watched_dirs.retain(|directory| {
            let moved = event
                .paths
                .iter()
                .any(|path| event_path(path) == event_path(directory));
            if moved && let Err(error) = watcher.unwatch(directory) {
                tracing::debug!(%error, path = %directory.display(), "watch of a moved folder had already ended");
            }
            !moved
        });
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

    fn set_targets(&mut self, directories: BTreeSet<PathBuf>) {
        let fallback = match self {
            Self::Native(watcher) => {
                if watcher.set_targets(directories) {
                    false
                } else {
                    tracing::warn!(
                        "OS Score file watching could not watch every linked Score directory; falling back to polling"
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

    fn drop_moved(&mut self, event: &Event) {
        match self {
            Self::Native(watcher) => watcher.drop_moved(event),
            Self::Poll => {}
        }
    }

    fn polls(&self) -> bool {
        matches!(self, Self::Poll)
    }
}

/// Watches the files behind the Score the active Project links and applies changes.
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

fn absolute(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Returns the nearest existing folder above a file, where the file or a folder
/// leading to it appears.
fn watch_directory(path: &Path) -> Option<PathBuf> {
    absolute(path)
        .ancestors()
        .skip(1)
        .find(|directory| directory.is_dir())
        .map(Path::to_path_buf)
}

/// Returns the form in which paths of events and watched files compare equal.
fn event_path(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        PathBuf::from(path.to_string_lossy().to_lowercase())
    }
    #[cfg(not(windows))]
    {
        path.to_path_buf()
    }
}

/// Whether an event may have changed what one of the watched files holds.
///
/// Reading a file is no change. A folder matters only when it appears or
/// disappears, because its own metadata moves with every file inside it.
fn event_touches(event: &Event, targets: &[PathBuf]) -> bool {
    if event.need_rescan() {
        return true;
    }
    let entry_moved = match event.kind {
        EventKind::Access(AccessKind::Close(AccessMode::Write)) => false,
        EventKind::Access(_) => return false,
        EventKind::Create(_) | EventKind::Remove(_) | EventKind::Modify(ModifyKind::Name(_)) => {
            true
        }
        EventKind::Any | EventKind::Modify(_) | EventKind::Other => false,
    };
    event.paths.iter().any(|path| {
        let path = event_path(path);
        targets
            .iter()
            .any(|target| *target == path || (entry_moved && target.starts_with(&path)))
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
    let mut pending: Option<ScoreInputs> = None;
    let mut failed: Option<ScoreInputs> = None;
    let mut watched = WatchedFiles::default();
    let mut dirty_since: Option<Instant> = None;
    let mut retry_at: Option<Instant> = None;
    let mut poll_at = Instant::now() + POLL_INTERVAL;
    let mut evaluate = true;
    let mut refresh_files = true;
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
                        backend.drop_moved(&event);
                        if event_touches(&event, &watched.targets) {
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
                refresh_files = true;
            }
            if dirty_since.is_none() {
                if retry_at.is_some_and(|retry| now >= retry) {
                    retry_at = None;
                    evaluate = true;
                }
                if backend.polls() && now >= poll_at {
                    poll_at = now + POLL_INTERVAL;
                    evaluate = true;
                    refresh_files = true;
                }
            }
            if !evaluate {
                continue;
            }
        }
        evaluate = false;
        #[cfg(test)]
        let _sync_ack = sync_ack.take().map(SyncAck);
        let mut refresh = std::mem::take(&mut refresh_files);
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
        let next_link = link.map(|link| (snapshot.canonical.project_id.clone(), link.path.clone()));
        if next_link != watched.link {
            watched.link = next_link;
            dirty_since = None;
            pending = None;
            failed = None;
            refresh = true;
        }
        if dirty_since.is_some() && !refresh {
            continue;
        }
        let reflected = state.reflected_for(&snapshot);
        if refresh || !watched.belong_to(reflected.as_ref()) {
            watched.refresh(&mut backend, reflected, failed.as_ref());
        }
        let observed = &watched.observed;
        let current = state.score_sync_status();
        let verdict = judge(
            link,
            watched
                .reflected
                .as_ref()
                .map(|reflected| &reflected.inputs),
            observed,
        )
        .restoring(current.state);
        let (Verdict::Changed, Some(link)) = (verdict, link) else {
            pending = None;
            failed = None;
            let target_status = status_of(&snapshot.canonical, link, verdict, &current);
            if target_status != current {
                if let Some(_writer) = lock_if_unchanged(&state, &snapshot, observed, verdict) {
                    state.set_score_sync(target_status);
                } else {
                    retry_at = Some(Instant::now() + BUSY_RETRY);
                }
            }
            continue;
        };
        if failed
            .as_ref()
            .is_some_and(|failed| failed.unchanged_in(observed))
        {
            continue;
        }
        if !pending
            .as_ref()
            .is_some_and(|pending| pending.unchanged_in(observed))
        {
            let Some(_writer) = lock_if_unchanged(&state, &snapshot, observed, verdict) else {
                retry_at = Some(Instant::now() + BUSY_RETRY);
                continue;
            };
            pending = Some(observed.clone());
            state.set_score_sync(status_of(
                &snapshot.canonical,
                Some(link),
                verdict,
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
        let Some(mut writer) = lock_if_unchanged(&state, &snapshot, observed, verdict) else {
            retry_at = Some(Instant::now() + BUSY_RETRY);
            continue;
        };
        pending = None;
        let Err(failure) = super::project::synchronize_score(&state, &mut writer) else {
            failed = None;
            continue;
        };
        if failure.error.code == ErrorCode::Conflict {
            dirty_since = Some(Instant::now());
            continue;
        }
        state.set_score_sync(failed_status(
            &snapshot.canonical.project_id,
            &link.path,
            failure_diagnostics(&failure.error),
        ));
        let mut attempted = observed.clone();
        attempted.extend(failure.inputs);
        failed = Some(attempted);
        evaluate = true;
        refresh_files = true;
    }
}

/// Takes the Project's write lock if the verdict still holds under it.
///
/// The judgement made on the published state can be stale while another
/// command is writing, so it is made again once the lock is held.
fn lock_if_unchanged<'a>(
    state: &'a HostState,
    expected: &ProjectSnapshot,
    observed: &ScoreInputs,
    verdict: Verdict,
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
    let reflected = state.reflected_for(&current);
    let now = judge(
        current.score_link.as_ref(),
        reflected.as_ref().map(|reflected| &reflected.inputs),
        observed,
    )
    .restoring(current_state);
    (now == verdict).then_some(writer)
}

/// Builds the status the verdict calls for.
fn status_of(
    canonical: &CanonicalState,
    link: Option<&ScoreLinkView>,
    verdict: Verdict,
    current: &ScoreSyncStatus,
) -> ScoreSyncStatus {
    let project_id = canonical.project_id.clone();
    let Some(link) = link else {
        return ScoreSyncStatus {
            project_id,
            ..ScoreSyncStatus::default()
        };
    };
    if verdict == Verdict::Failed {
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

pub(super) fn unreadable_score(path: &str) -> String {
    format!("the linked Score file could not be read: {path}")
}

fn unreadable(path: &str) -> Vec<ScoreDiagnostic> {
    vec![ScoreDiagnostic {
        severity: riffra_api::output::ScoreDiagnosticSeverity::Error,
        path: String::new(),
        message: unreadable_score(path),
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

pub(super) fn failure_diagnostics(error: &ProtocolError) -> Vec<ScoreDiagnostic> {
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
        watcher.synchronize();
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
        watcher.synchronize();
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
        watcher.synchronize();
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
        std::fs::create_dir_all(root.join("b")).unwrap();
        std::fs::write(root.join("b/score.yaml"), &yaml_a).unwrap();
        let score_b = std::fs::canonicalize(root.join("b/score.yaml")).unwrap();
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
        backend.set_targets(BTreeSet::from([root.join("missing")]));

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
    fn the_verdict_follows_the_files_the_score_base_and_the_unreflected_flag() {
        // Arrange
        let root = std::env::temp_dir().join(format!(
            "riffra-score-watch-verdict-{}",
            riffra_core::new_instance_id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let score = root.join("score.yaml");
        let state = root.join("state.json");
        let observe = |yaml: &str, plugin_state: &str| {
            std::fs::write(&score, yaml).unwrap();
            std::fs::write(&state, plugin_state).unwrap();
            ScoreInputs::default().observe([score.as_path(), state.as_path()])
        };
        let linked = |base, unreflected| ScoreLinkView {
            path: score.to_string_lossy().into_owned(),
            ..link(base, unreflected)
        };
        let reflected = observe("a", "1");
        let same = reflected.clone();
        let new_state = observe("a", "2");
        let new_yaml = observe("b", "1");
        std::fs::remove_file(&score).unwrap();
        let missing = reflected.observe(reflected.paths());
        let _ = std::fs::remove_dir_all(root);

        for (base, unreflected, known, observed, expected) in [
            (Some("a"), false, true, &same, Verdict::Synced),
            (Some("a"), false, true, &new_state, Verdict::Changed),
            (Some("a"), false, true, &new_yaml, Verdict::Changed),
            (Some("a"), false, false, &same, Verdict::Changed),
            (Some("a"), true, true, &same, Verdict::Unreflected),
            (Some("a"), true, false, &same, Verdict::Unreflected),
            (Some("a"), true, true, &new_state, Verdict::Held),
            (Some("a"), true, true, &new_yaml, Verdict::Held),
            (None, false, false, &same, Verdict::Held),
            (Some("a"), false, true, &missing, Verdict::Failed),
        ] {
            // Act
            let verdict = judge(
                Some(&linked(base, unreflected)),
                known.then_some(&reflected),
                observed,
            );

            // Assert
            assert_eq!(verdict, expected, "{base:?} {unreflected} {known}");
        }
        assert_eq!(judge(None, None, &same), Verdict::Unlinked);
        assert_eq!(
            Verdict::Synced.restoring(ScoreSyncState::Failed),
            Verdict::Changed
        );
    }

    #[test]
    fn only_events_that_may_change_a_watched_file_are_accepted() {
        use notify::event::{CreateKind, DataChange, MetadataKind, RemoveKind};

        // Arrange
        let song = std::env::temp_dir().join("song");
        let targets = [event_path(&song.join("voices/lead.json"))];
        let write = EventKind::Modify(ModifyKind::Data(DataChange::Any));

        for (kind, path, expected) in [
            (write, "voices/lead.json", true),
            (EventKind::Create(CreateKind::Any), "voices/lead.json", true),
            (EventKind::Remove(RemoveKind::Any), "voices", true),
            (write, "voices/other.json", false),
            (write, "lead.json", false),
            (
                EventKind::Modify(ModifyKind::Metadata(MetadataKind::Any)),
                "voices",
                false,
            ),
            (EventKind::Modify(ModifyKind::Any), "voices", false),
            (
                EventKind::Access(AccessKind::Open(AccessMode::Any)),
                "voices/lead.json",
                false,
            ),
        ] {
            // Act
            let touches = event_touches(&Event::new(kind).add_path(song.join(path)), &targets);

            // Assert
            assert_eq!(touches, expected, "{kind:?} {path}");
        }
    }

    #[test]
    fn files_the_score_reads_are_reflected_and_retried_after_a_failure() {
        // Arrange
        let root = std::env::temp_dir().join(format!(
            "riffra-score-watch-inputs-{}",
            riffra_core::new_instance_id()
        ));
        let score_path = root.join("score.yaml");
        let yaml = |state: &str| {
            score_yaml("1").replace(
                r#""plugin":"Bass""#,
                &format!(r#""plugin":"Bass","state":"{state}""#),
            )
        };
        let plugin_state = |data: &str| {
            serde_json::json!({
                "schemaVersion": 2,
                "pluginIdentifier": "bass-class",
                "pluginPath": "Bass.vst3",
                "parameterValues": [],
                "stateData": data,
            })
            .to_string()
        };
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("lead.json"), plugin_state("b25l")).unwrap();
        let (state, _) = linked_watch_state(&root, &score_path, &yaml("lead.json"));
        let watcher = ScoreWatcher::start(&state).unwrap();
        wait_for_score_state(&state, ScoreSyncState::Synced, None);
        watcher.synchronize();
        let before = state.project.read().canonical.sequence;
        let reflected_state = || {
            let snapshot = state.project.read();
            snapshot.canonical.session.arrangement.tracks[0]
                .instrument
                .as_ref()
                .unwrap()
                .as_vst3()
                .unwrap()
                .state_data
                .as_deref()
                .map(str::to_owned)
        };

        // Act and assert: a changed state file alone is reflected
        std::fs::write(root.join("lead.json"), plugin_state("dHdv")).unwrap();
        wait_for_score_state(&state, ScoreSyncState::Synced, Some(before + 1));
        assert_eq!(reflected_state().as_deref(), Some("dHdv"));

        // Act and assert: correcting a broken state file retries the reflection
        std::fs::write(root.join("lead.json"), "broken").unwrap();
        wait_for_score_state(&state, ScoreSyncState::Failed, None);
        std::fs::write(root.join("lead.json"), plugin_state("dGhyZWU=")).unwrap();
        wait_for_score_state(&state, ScoreSyncState::Synced, Some(before + 2));
        assert_eq!(reflected_state().as_deref(), Some("dGhyZWU="));

        // Act and assert: so does a file that appears in a folder that was missing
        std::fs::write(&score_path, yaml("voices/lead.json")).unwrap();
        wait_for_score_state(&state, ScoreSyncState::Failed, None);
        std::fs::create_dir_all(root.join("voices")).unwrap();
        std::fs::write(root.join("voices/lead.json"), plugin_state("Zm91cg==")).unwrap();
        wait_for_score_state(&state, ScoreSyncState::Synced, Some(before + 3));
        assert_eq!(reflected_state().as_deref(), Some("Zm91cg=="));

        // Act and assert: a folder that takes the place of a removed one is watched
        std::fs::remove_dir_all(root.join("voices")).unwrap();
        wait_for_score_state(&state, ScoreSyncState::Failed, None);
        std::fs::create_dir_all(root.join("voices")).unwrap();
        std::fs::write(root.join("voices/lead.json"), plugin_state("Zml2ZQ==")).unwrap();
        wait_for_score_state(&state, ScoreSyncState::Synced, Some(before + 4));
        std::fs::write(root.join("voices/lead.json"), plugin_state("c2l4")).unwrap();
        wait_for_score_state(&state, ScoreSyncState::Synced, Some(before + 5));
        assert_eq!(reflected_state().as_deref(), Some("c2l4"));
        assert_eq!(state.project.read().canonical.sequence, before + 5);

        watcher.shutdown();
        drop(state);
        let _ = std::fs::remove_dir_all(root);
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
        let same = status_of(&canonical, Some(&held), Verdict::Held, &current);
        canonical.project_id = "other-project".into();
        let other = status_of(&canonical, Some(&held), Verdict::Held, &current);

        // Assert
        assert_eq!(same.state, ScoreSyncState::Held);
        assert_eq!(same.sequence, Some(8));
        assert_eq!(same.diagnostics, vec![warning]);
        assert!(other.diagnostics.is_empty());
    }
}
