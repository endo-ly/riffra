//! File watching for the active Project's linked Score YAML.

use super::HostState;
use riffra_api::output::{ScoreDiagnostic, ScoreSyncState, ScoreSyncStatus};
use riffra_control::ProtocolError;
use riffra_core::{CanonicalState, CommitSource, Origin};
use riffra_host::open_project::{ProjectWriter, ScoreLinkView};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const POLL_INTERVAL: Duration = Duration::from_millis(250);
const SETTLE_TIME: Duration = Duration::from_millis(500);

struct Pending {
    project_id: String,
    path: String,
    yaml: String,
    since: Instant,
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
    /// Returns the file's text, comparing its contents so an edit that keeps
    /// the size and modification-time granularity is not missed.
    fn read(&mut self, path: &str) -> Option<&str> {
        let content = std::fs::read_to_string(path).ok();
        if self.path != path || self.content != content {
            self.path = path.to_owned();
            self.content = content;
        }
        self.content.as_deref()
    }
}

struct WatcherState {
    stop: Arc<AtomicBool>,
    thread: Mutex<Option<std::thread::JoinHandle<()>>>,
}

/// Watches the one Score file the active Project links and applies changes.
pub(super) struct ScoreWatcher {
    state: Arc<WatcherState>,
}

impl ScoreWatcher {
    pub(super) fn start(state: &Arc<HostState>) -> Option<Self> {
        let worker = Arc::new(WatcherState {
            stop: Arc::new(AtomicBool::new(false)),
            thread: Mutex::new(None),
        });
        let shared = Arc::downgrade(state);
        let worker_for_thread = Arc::clone(&worker);
        let thread = std::thread::Builder::new()
            .name("riffra-score-sync".into())
            .spawn(move || run(&shared, &worker_for_thread))
            .map_err(|error| tracing::warn!(%error, "Score watcher could not be started"))
            .ok()?;
        *worker
            .thread
            .lock()
            .expect("Score watcher lock was poisoned") = Some(thread);
        Some(Self { state: worker })
    }

    pub(super) fn shutdown(&self) {
        self.state.stop.store(true, Ordering::Release);
        let thread = self
            .state
            .thread
            .lock()
            .expect("Score watcher lock was poisoned")
            .take();
        if let Some(thread) = thread
            && thread.join().is_err()
        {
            tracing::warn!("Score watcher thread panicked");
        }
    }
}

fn run(shared: &std::sync::Weak<HostState>, worker: &WatcherState) {
    let mut pending: Option<Pending> = None;
    let mut failed: Option<Pending> = None;
    let mut watched = WatchedFile::default();
    while !worker.stop.load(Ordering::Acquire) {
        std::thread::sleep(POLL_INTERVAL);
        if worker.stop.load(Ordering::Acquire) {
            break;
        }
        let Some(state) = shared.upgrade() else {
            break;
        };
        if state.lifecycle.shutting_down.load(Ordering::Acquire) {
            break;
        }
        let snapshot = state.project.read();
        let link = snapshot.score_link.as_ref();
        let file = link.and_then(|link| watched.read(&link.path));
        let current = state.score_sync_status();
        let verdict = judge(link, file, current.state);
        let (Verdict::Changed, Some(link), Some(yaml)) = (&verdict, link, file) else {
            pending = None;
            failed = None;
            let target = status_of(&snapshot.canonical, link, &verdict, &current);
            if target != current
                && let Some(_writer) = lock_if_unchanged(&state, &snapshot, file, &verdict)
            {
                state.set_score_sync(target);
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
                continue;
            };
            pending = Some(Pending {
                project_id: project_id.clone(),
                path: link.path.clone(),
                yaml: yaml.to_owned(),
                since: Instant::now(),
            });
            state.set_score_sync(status_of(
                &snapshot.canonical,
                Some(link),
                &verdict,
                &current,
            ));
            continue;
        }
        if pending
            .as_ref()
            .is_some_and(|item| item.since.elapsed() < SETTLE_TIME)
        {
            continue;
        }
        if state
            .audio
            .status()
            .is_ok_and(|status| status.recording.active || status.recording.processing)
        {
            continue;
        }
        let Some(mut writer) = lock_if_unchanged(&state, &snapshot, file, &verdict) else {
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
    let project_id = Some(canonical.project_id.clone());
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
        project_id: Some(project_id.into()),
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
    use std::path::Path;

    #[test]
    fn restoring_accepted_yaml_after_failure_recomputes_warnings() {
        use riffra_api::output::{
            PluginEntry, PluginFormat, PluginRole, PluginScanState, ScanReport,
        };

        let root = std::env::temp_dir().join(format!(
            "riffra-score-watch-{}",
            riffra_core::new_instance_id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let score_path = root.join("score.yaml");
        let plugin_path = root.join("Bass.vst3");
        std::fs::create_dir_all(&plugin_path).unwrap();
        let yaml = r#"{
            "meta":{"title":"Warnings","bpm":120,"meter":"4/4","tuning":"12edo","gate":1},
            "form":[{"section":"verse","bars":1,"tonic":"C","scale":"ionian"}],
            "instruments":{"bass":{"source":{"vst3":{"plugin":"Bass"}}}},
            "sections":{"verse":{"parts":{"main":{"instrument":"bass","phrase":"theme"}},"events":[{"kind":"dynamics","instrument":"bass","from":0,"to":100,"duration_quarters":4,"at":{"bar":1,"step":1}}]}},
            "phrases":{"theme":["1 - - - | 3 - - - | 5 - - - | 1' - - -"]}
        }"#;
        std::fs::write(&score_path, yaml).unwrap();
        riffra_catalog::plugins::catalog::save(
            &root,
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
        let imported = riffra_score::score_yaml::import::import(
            &riffra_api::params::ProjectImportScoreParams {
                path: score_path.clone(),
                bindings: Default::default(),
            },
            &root,
            crate::test_support::empty_built_in_catalog(),
            Path::new("unused"),
            Path::new("unused"),
        )
        .unwrap();
        // The dynamics ramp pushes the last two notes past velocity 127.
        assert_eq!(imported.diagnostics.len(), 2);
        assert!(
            imported
                .diagnostics
                .iter()
                .all(|diagnostic| diagnostic.severity
                    == riffra_api::output::ScoreDiagnosticSeverity::Warning)
        );
        let state = HostState::for_test(
            &root,
            imported.session.clone(),
            riffra_engine::AudioSupervisor::offline("test"),
            true,
        );
        let _ = state
            .project
            .write(crate::test_support::commit_source())
            .commit(|mut app| app.adopt_head_as_score_base())
            .unwrap();
        let canonical = state.project.read().canonical.clone();
        state.set_score_sync(super::super::state::score_sync_of(
            &canonical,
            imported.diagnostics.clone(),
        ));
        let watcher = ScoreWatcher::start(&state).unwrap();
        let wait_for = |expected| {
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                let status = state.score_sync_status();
                if status.state == expected {
                    break status;
                }
                assert!(
                    Instant::now() < deadline,
                    "unexpected score status: {status:?}"
                );
                std::thread::sleep(Duration::from_millis(25));
            }
        };
        std::fs::write(&score_path, "not: [valid").unwrap();
        let failed = wait_for(ScoreSyncState::Failed);
        assert_eq!(
            failed.diagnostics[0].severity,
            riffra_api::output::ScoreDiagnosticSeverity::Error
        );
        std::fs::write(&score_path, yaml).unwrap();
        let restored = wait_for(ScoreSyncState::Synced);
        assert_eq!(restored.diagnostics, imported.diagnostics);
        watcher.shutdown();
        drop(state);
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
            project_id: Some("project".into()),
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
