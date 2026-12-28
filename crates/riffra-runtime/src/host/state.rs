use super::HostError;
use crate::events::{HostEventHub, HostEventSubscription};
use crate::jobs::JobRegistry;
use crate::projects;
use crate::render;
use riffra_catalog::instrument::BuiltInInstrumentCatalog;
use riffra_catalog::plugins;
use riffra_control::HostIdentity;
use riffra_core::CanonicalState;
use riffra_engine::AudioPreferences;
use riffra_engine::RuntimeBinaries;
use riffra_engine::SharedHostEventSink;
use riffra_engine::audio::AudioSupervisor;
use riffra_engine::runtime::RuntimeReconciler;
use riffra_host::{DataRootLease, LibraryDb, ProjectStore};
use riffra_score::score_yaml::inputs::ScoreInputs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::{Arc, Mutex, Weak};

pub(crate) struct HostState {
    pub(super) score_sync: Mutex<riffra_api::output::ScoreSyncStatus>,
    pub(super) score_watch_handle: Mutex<Option<super::score_watch::ScoreWatchHandle>>,
    /// Held for one whole Score rebuild, so that the watcher and an explicit
    /// rebuild never prepare candidates against each other. Taken before the
    /// Project writer.
    pub(super) score_rebuild: Mutex<()>,
    /// Unknown until a Score build succeeds for the opened Project.
    pub(super) reflected_score: Mutex<Option<Arc<ReflectedScore>>>,
    pub(super) lease: Mutex<Option<DataRootLease>>,
    pub(super) audition_cache_cleanup: Mutex<Option<render::AuditionCacheCleanup>>,
    pub(super) identity: HostIdentity,
    pub(crate) data_root: PathBuf,
    pub(crate) project: riffra_host::open_project::ProjectCell,
    pub(crate) audio: AudioSupervisor,
    pub(crate) safe_mode: bool,
    pub(super) project_store: ProjectStore,
    pub(crate) library_db: LibraryDb,
    pub(crate) runtime: Arc<RuntimeReconciler<AudioSupervisor>>,
    pub(crate) built_in_instruments: Arc<BuiltInInstrumentCatalog>,
    pub(super) showcase_resources_root: PathBuf,
    pub(super) events: SharedHostEventSink,
    pub(super) event_hub: Arc<HostEventHub>,
    pub(crate) output_listeners: super::output::OutputListeners,
    pub(super) binaries: RuntimeBinaries,
    pub(super) render_worker: render::RenderWorker,
    pub(super) instrument_cache: render::InstrumentCache,
    pub(super) jobs: JobRegistry,
    pub(super) audio_preferences: Mutex<AudioPreferences>,
    pub(super) startup_gate: Mutex<()>,
    pub(super) lifecycle: super::lifecycle::HostLifecycle,
    pub(super) shutdown_requested: AtomicBool,
    pub(super) plugin_persistence_commands:
        Mutex<Option<std::sync::mpsc::Sender<super::persistence::PluginPersistenceCommand>>>,
    pub(super) rig: Mutex<super::rig::RigHost>,
    pub(crate) plugin_observations: Arc<super::observations::PluginObservations>,
    pub(super) audition: Mutex<Option<super::audition::Audition>>,
    pub(super) audition_epoch: AtomicU64,
    pub(super) audition_rebuild: AtomicU64,
    /// The Arc that owns this state, taken weakly so background work can report
    /// back without keeping the Host alive.
    pub(super) owner_weak: Weak<HostState>,
}

/// The files the score base of a linked Project was built from.
pub(super) struct ReflectedScore {
    project_id: String,
    path: String,
    pub(super) inputs: ScoreInputs,
}

/// Initial Score synchronization state derived from the active Project.
pub(crate) fn initial_score_sync(
    canonical: &CanonicalState,
) -> riffra_api::output::ScoreSyncStatus {
    score_sync_of(canonical, Vec::new())
}

/// Reports a linked Score as synchronized, or unreflected when the Project holds
/// changes the Score file does not have, with its candidate diagnostics.
pub(crate) fn score_sync_of(
    canonical: &CanonicalState,
    diagnostics: Vec<riffra_api::output::ScoreDiagnostic>,
) -> riffra_api::output::ScoreSyncStatus {
    let Some(source) = canonical.session.score_source.as_ref() else {
        return riffra_api::output::ScoreSyncStatus {
            state: riffra_api::output::ScoreSyncState::Unlinked,
            project_id: canonical.project_id.clone(),
            ..riffra_api::output::ScoreSyncStatus::default()
        };
    };
    riffra_api::output::ScoreSyncStatus {
        state: if source.path.is_none() {
            riffra_api::output::ScoreSyncState::Unlinked
        } else if canonical.history.unreflected {
            riffra_api::output::ScoreSyncState::Unreflected
        } else {
            riffra_api::output::ScoreSyncState::Synced
        },
        project_id: canonical.project_id.clone(),
        path: source.path.clone(),
        sequence: Some(canonical.sequence),
        updated_at_ms: Some(canonical.session.updated_at_ms),
        diagnostics,
    }
}

impl HostState {
    /// Returns the current Score synchronization state of the active Project.
    pub(crate) fn score_sync_status(&self) -> riffra_api::output::ScoreSyncStatus {
        self.score_sync
            .lock()
            .expect("Score sync lock was poisoned")
            .clone()
    }

    /// Returns the files the active Project's score base was built from, if a
    /// build of the Score at `path` succeeded since the Project was opened.
    pub(super) fn reflected_score(
        &self,
        project_id: &str,
        path: &str,
    ) -> Option<Arc<ReflectedScore>> {
        self.reflected_score
            .lock()
            .expect("reflected Score lock was poisoned")
            .clone()
            .filter(|reflected| reflected.project_id == project_id && reflected.path == path)
    }

    /// Keeps the files a Project's new score base was built from.
    pub(super) fn set_reflected_score(&self, project_id: &str, path: &str, inputs: ScoreInputs) {
        *self
            .reflected_score
            .lock()
            .expect("reflected Score lock was poisoned") = Some(Arc::new(ReflectedScore {
            project_id: project_id.to_owned(),
            path: path.to_owned(),
            inputs,
        }));
    }

    /// Makes the files behind the score base unknown for a newly opened Project.
    pub(super) fn forget_reflected_score(&self) {
        *self
            .reflected_score
            .lock()
            .expect("reflected Score lock was poisoned") = None;
    }

    /// Replaces `reflected` with an observation that found the same content, so
    /// that files read by now settled are not read again.
    pub(super) fn renew_reflected_score(
        &self,
        reflected: &Arc<ReflectedScore>,
        observed: ScoreInputs,
    ) {
        let mut current = self
            .reflected_score
            .lock()
            .expect("reflected Score lock was poisoned");
        if current
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, reflected))
        {
            *current = Some(Arc::new(ReflectedScore {
                project_id: reflected.project_id.clone(),
                path: reflected.path.clone(),
                inputs: observed,
            }));
        }
    }

    pub(super) fn set_score_sync(&self, status: riffra_api::output::ScoreSyncStatus) {
        let mut current = self
            .score_sync
            .lock()
            .expect("Score sync lock was poisoned");
        if *current == status {
            return;
        }
        current.clone_from(&status);
        drop(current);
        self.events
            .emit(crate::HostEvent::ScoreSyncStatusChanged(status));
    }
}

impl HostState {
    pub(super) fn identity(&self) -> &HostIdentity {
        &self.identity
    }

    /// Reports whether the native audio engine is capturing or finalizing input.
    pub(super) fn recording_active(&self) -> riffra_engine::NativeAudioResult<bool> {
        self.audio
            .query()
            .status()
            .map(|status| status.recording.active || status.recording.processing)
    }

    /// Returns the Host that owns this state, if it is still running.
    pub(super) fn owner(&self) -> Option<Arc<HostState>> {
        self.owner_weak.upgrade()
    }

    /// Takes ownership of the Data Root lease for the Host lifetime.
    pub(super) fn adopt_data_root_lease(&self, lease: DataRootLease) {
        *self
            .lease
            .lock()
            .expect("Host data root lease lock was poisoned") = Some(lease);
    }

    /// Releases the Data Root lease so another Host can open the root even
    /// while background owners still hold a state reference.
    pub(super) fn release_data_root_lease(&self) {
        if let Ok(mut lease) = self.lease.lock() {
            lease.take();
        }
    }

    pub(crate) fn subscribe_events(&self) -> Option<HostEventSubscription> {
        self.event_hub.subscribe()
    }

    pub(super) fn canonical(&self) -> Result<CanonicalState, HostError> {
        Ok(self.project.read().canonical.clone())
    }

    pub(super) fn capture_startup_target(
        &self,
    ) -> Result<riffra_engine::startup::StartupTarget, String> {
        let snapshot = self.project.read();
        Ok(riffra_engine::startup::StartupTarget {
            project_id: snapshot.canonical.project_id.clone(),
            canonical: riffra_core::CanonicalSnapshot {
                session: Arc::new(snapshot.canonical.session.clone()),
                work: Arc::new(snapshot.canonical.work.clone()),
                sequence: snapshot.canonical.sequence,
            },
        })
    }

    pub(super) fn bootstrap(&self) -> Result<riffra_api::output::HostBootstrap, HostError> {
        let snapshot = self.project.read();
        Ok(riffra_api::output::HostBootstrap {
            canonical: crate::client_state::canonical_state(snapshot.canonical.clone()),
            project_state: projects::state(&self.project_store, &snapshot.canonical.project_id)
                .map_err(HostError::State)?,
            plugin_catalog: plugins::load(&self.data_root)
                .map_err(|error| HostError::State(error.to_string()))?,
            runtime_started: self.audio.lifecycle().startup_completed(),
            runtime_startup_finished: self.audio.lifecycle().startup_finished(),
            runtime_projection: self.runtime.status(),
            audio_status: self
                .audio
                .query()
                .status()
                .map_err(|error| HostError::State(error.to_string()))?,
            recovered: snapshot.recovered,
            safe_mode: self.safe_mode,
            data_root: self.data_root.clone(),
            score_sync: self.score_sync_status(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    impl HostState {
        pub(crate) fn for_test(
            data_root: &std::path::Path,
            session: riffra_core::CreativeSession,
            audio: AudioSupervisor,
            safe_mode: bool,
        ) -> Arc<Self> {
            let library_db = LibraryDb::open(data_root).unwrap();
            let project_store = ProjectStore::new(library_db.clone());
            let initialized = project_store.initialize().unwrap();
            let lease = DataRootLease::acquire(data_root).unwrap();
            let binaries =
                RuntimeBinaries::new(data_root.join("riffra-engine"), data_root.join("sonalloy"));
            let event_hub = HostEventHub::new(Arc::new(crate::NoopHostEventSink));
            let events: SharedHostEventSink = event_hub.clone();
            let runtime = Arc::new(
                RuntimeReconciler::with_status_listener(Arc::new(audio.clone()), Arc::new(|_| {}))
                    .unwrap(),
            );
            let output_listeners = crate::host::output::OutputListeners::start(
                audio.clone(),
                Arc::clone(&runtime),
                safe_mode,
            )
            .unwrap();
            Arc::new_cyclic(|owner| Self {
                owner_weak: owner.clone(),
                lease: Mutex::new(Some(lease)),
                audition_cache_cleanup: Mutex::new(None),
                score_sync: Mutex::new(initial_score_sync(
                    &crate::test_support::app_core("", session.clone(), 0).canonical_state(),
                )),
                score_watch_handle: Mutex::new(None),
                score_rebuild: Mutex::new(()),
                reflected_score: Mutex::new(None),
                identity: HostIdentity::new(),
                data_root: data_root.to_path_buf(),
                project: riffra_host::open_project::ProjectCell::new(
                    riffra_host::open_project::OpenProject {
                        storage: initialized.storage,
                        core: crate::test_support::app_core(&initialized.project_id, session, 0),
                        recovered: false,
                    },
                ),
                audio,
                safe_mode,
                project_store,
                library_db,
                runtime,
                built_in_instruments: Arc::new(
                    crate::test_support::empty_built_in_catalog().clone(),
                ),
                showcase_resources_root: data_root.to_path_buf(),
                jobs: JobRegistry::new(Arc::clone(&events)),
                events,
                event_hub,
                output_listeners,
                render_worker: render::RenderWorker::new(binaries.engine.clone()),
                instrument_cache: render::InstrumentCache::default(),
                binaries,
                audio_preferences: Mutex::new(AudioPreferences::default()),
                startup_gate: Mutex::new(()),
                lifecycle: super::super::lifecycle::HostLifecycle::new(),
                shutdown_requested: AtomicBool::new(false),
                plugin_persistence_commands: Mutex::new(None),
                rig: Mutex::new(super::super::rig::RigHost::new(data_root)),
                plugin_observations: Arc::new(
                    super::super::observations::PluginObservations::default(),
                ),
                audition: Mutex::new(None),
                audition_epoch: AtomicU64::new(0),
                audition_rebuild: AtomicU64::new(0),
            })
        }
    }
}
