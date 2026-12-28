use super::*;
use riffra_control::HOST_SHUTDOWN_BUDGET;
use riffra_engine::RuntimeStartupFinished;
use riffra_engine::runtime::RuntimeReconciler;
use std::time::{Duration, Instant};

const SHUTDOWN_STEP_TIMEOUT: Duration = Duration::from_secs(10);
const EDITOR_CAPTURE_TIMEOUT: Duration = Duration::from_secs(20);

/// Share of the shutdown budget kept for saving what the earlier steps
/// captured and for releasing the remaining resources.
const SAVE_RESERVE: Duration = Duration::from_secs(20);

/// Bounds the whole shutdown sequence, so a process waiting for this Host can
/// rely on [`HOST_SHUTDOWN_BUDGET`].
struct ShutdownBudget {
    capture_by: Instant,
    finish_by: Instant,
}

impl ShutdownBudget {
    fn start() -> Self {
        let started = Instant::now();
        Self {
            capture_by: started + (HOST_SHUTDOWN_BUDGET - SAVE_RESERVE),
            finish_by: started + HOST_SHUTDOWN_BUDGET,
        }
    }

    /// Time a step that runs before saving may take.
    fn before_save(&self, step: Duration) -> Duration {
        step.min(self.capture_by.saturating_duration_since(Instant::now()))
    }

    /// Time a step that saves or releases may take.
    fn before_exit(&self, step: Duration) -> Duration {
        step.min(self.finish_by.saturating_duration_since(Instant::now()))
    }
}

pub(super) struct HostLifecycle {
    gate: RwLock<()>,
    pub(super) shutting_down: AtomicBool,
}

pub(super) type LifecycleGuard<'a> = std::sync::RwLockReadGuard<'a, ()>;

impl HostLifecycle {
    pub(super) fn new() -> Self {
        Self {
            gate: RwLock::new(()),
            shutting_down: AtomicBool::new(false),
        }
    }
    pub(super) fn enter(&self) -> Result<LifecycleGuard<'_>, ProtocolError> {
        let guard = self.gate.read().expect("host lifecycle lock was poisoned");
        if self.shutting_down.load(Ordering::Acquire) {
            return Err(ProtocolError::new(
                ErrorCode::HostUnavailable,
                "Riffra Host has shut down",
            ));
        }
        Ok(guard)
    }
    pub(super) fn request_shutdown(&self) {
        self.shutting_down.store(true, Ordering::Release);
    }
    fn close(&self, timeout: Duration) -> bool {
        self.request_shutdown();
        let deadline = Instant::now() + timeout;
        loop {
            match self.gate.try_write() {
                Ok(guard) => {
                    drop(guard);
                    return true;
                }
                Err(std::sync::TryLockError::Poisoned(_)) => {
                    panic!("host lifecycle lock was poisoned")
                }
                Err(std::sync::TryLockError::WouldBlock) => {
                    if Instant::now() >= deadline {
                        return false;
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
        }
    }
}

struct AudioStartupGuard {
    audio: Arc<AudioSupervisor>,
    armed: bool,
}

impl AudioStartupGuard {
    fn new(audio: Arc<AudioSupervisor>) -> Self {
        Self { audio, armed: true }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for AudioStartupGuard {
    fn drop(&mut self) {
        if self.armed {
            self.audio.lifecycle().force_shutdown();
        }
    }
}

impl DawHost {
    /// Opens a live Host, acquires its Data Root lease, and publishes Host
    /// control after canonical state is ready.
    pub fn open(config: HostConfig, events: SharedHostEventSink) -> Result<Self, HostError> {
        let identity = HostIdentity::new();
        std::fs::create_dir_all(&config.data_root)
            .map_err(|error| HostError::DataRoot(error.to_string()))?;
        let lease = DataRootLease::acquire(&config.data_root).map_err(|error| {
            if error.kind() == std::io::ErrorKind::WouldBlock {
                HostError::DataRootInUse
            } else {
                HostError::DataRoot(error.to_string())
            }
        })?;
        let preferences = load_or_default(&config.data_root).map_err(HostError::State)?;
        let runtime_state = riffra_host::runtime_state::RuntimeStateGuard::prepare(
            &config.data_root,
            riffra_control::process_is_alive,
        );
        let event_hub = HostEventHub::new(events);
        let events: SharedHostEventSink = event_hub.clone();
        let audio = Arc::new(if config.safe_mode {
            AudioSupervisor::offline_with_events(
                "Safe Mode is active; native audio, MIDI, and external plugins remain isolated",
                Arc::clone(&events),
            )
        } else {
            AudioSupervisor::start(
                &config.binaries,
                preferences.clone(),
                Arc::clone(&events),
                Some(riffra_engine::audio::crash_breadcrumb_path(
                    &config.data_root,
                )),
                &config.data_root,
            )
        });
        let mut audio_startup = AudioStartupGuard::new(Arc::clone(&audio));
        let audition_cache_cleanup = crate::render::clear_audition_cache(&config.data_root);
        let library_db =
            riffra_host::LibraryDb::open(&config.data_root).map_err(HostError::State)?;
        let project_store = ProjectStore::new(library_db.clone());
        let (built_in_instruments, initialized) = std::thread::scope(|scope| {
            let catalog = scope.spawn(|| {
                riffra_catalog::instrument::BuiltInInstrumentCatalog::load(
                    &config.built_in_instruments_root,
                )
            });
            let initialized = scope.spawn(|| project_store.initialize());
            (catalog.join(), initialized.join())
        });
        let built_in_instruments = built_in_instruments
            .map_err(|_| {
                HostError::State("built-in instrument catalog initialization panicked".into())
            })?
            .map_err(HostError::State)?;
        let initialized = initialized
            .map_err(|_| HostError::Session("project initialization panicked".into()))?
            .map_err(|error| HostError::Session(error.to_string()))?;
        let runtime_events = Arc::clone(&events);
        let projection_audio = Arc::clone(&audio);
        let runtime = match RuntimeReconciler::with_status_listener(
            Arc::clone(&audio),
            Arc::new(move |status| {
                if let (Some(started), Some(completed)) =
                    (status.started_at_ms, status.completed_at_ms)
                {
                    projection_audio
                        .lifecycle()
                        .record_projection_duration(completed.saturating_sub(started));
                }
                runtime_events.emit(HostEvent::RuntimeProjectionStatus(status));
            }),
        ) {
            Ok(runtime) => Arc::new(runtime),
            Err(error) => return Err(HostError::State(error.to_string())),
        };
        let project = riffra_host::open_project::ProjectCell::new(
            riffra_host::open_project::OpenProject::initialized(initialized),
        );
        let output_listeners = super::output::OutputListeners::start(
            (*audio).clone(),
            Arc::clone(&runtime),
            config.safe_mode,
        )
        .map_err(HostError::State)?;
        let state = Arc::new_cyclic(|owner| HostState {
            owner_weak: owner.clone(),
            score_sync: Mutex::new(super::state::initial_score_sync(&project.read().canonical)),
            score_watch_handle: Mutex::new(None),
            score_rebuild: Mutex::new(()),
            reflected_score: Mutex::new(None),
            lease: Mutex::new(None),
            audition_cache_cleanup: Mutex::new(None),
            identity: identity.clone(),
            data_root: config.data_root.clone(),
            project,
            audio: (*audio).clone(),
            safe_mode: config.safe_mode,
            project_store,
            library_db,
            runtime,
            built_in_instruments: Arc::new(built_in_instruments),
            showcase_resources_root: config.showcase_resources_root.clone(),
            jobs: JobRegistry::new(Arc::clone(&events)),
            events,
            event_hub,
            output_listeners,
            binaries: config.binaries.clone(),
            render_worker: render::RenderWorker::new(config.binaries.engine.clone()),
            instrument_cache: render::InstrumentCache::default(),
            audio_preferences: Mutex::new(preferences.clone()),
            startup_gate: Mutex::new(()),
            lifecycle: HostLifecycle::new(),
            shutdown_requested: AtomicBool::new(false),
            plugin_persistence_commands: Mutex::new(None),
            rig: Mutex::new(super::rig::RigHost::new(&config.data_root)),
            plugin_observations: Arc::new(super::observations::PluginObservations::default()),
            audition: Mutex::new(None),
            audition_epoch: std::sync::atomic::AtomicU64::new(0),
            audition_rebuild: std::sync::atomic::AtomicU64::new(0),
        });
        if let Err(error) = audio.lifecycle().set_restart_preferences(preferences) {
            return Err(HostError::State(error.to_string()));
        }
        let host_for_restart = Arc::downgrade(&state);
        if let Err(error) =
            audio.lifecycle().set_runtime_restart_handler(Arc::new(move |runtime_audio, generation| {
                let Some(host) = host_for_restart.upgrade() else {
                    return;
                };
                if let Err(error) = host.reproject_after_audio_device_change() {
                    tracing::warn!(generation, error = %error, "audio runtime graph restoration failed after sidecar restart");
                    return;
                }
                if let Err(error) = runtime_audio.lifecycle().set_engine_transition_mute(false) {
                    tracing::warn!(generation, error = %error, "audio engine transition could not be completed after sidecar restart");
                }
            }))
        {
            return Err(HostError::State(error.to_string()));
        }
        if let Ok(canonical) = state.canonical() {
            library::index::refresh(
                &state.library_db,
                &canonical.project_id,
                &canonical.session,
                &canonical.work,
            );
        }
        let plugin_persistence = persistence::PluginStatePersistenceCoordinator::start(
            Arc::downgrade(&state),
            state.event_hub.subscribe_plugin_persistence(),
        );
        *state
            .plugin_persistence_commands
            .lock()
            .expect("Host plugin persistence lock was poisoned") =
            Some(plugin_persistence.commands.clone());
        let control = match ControlServer::start(Arc::clone(&state), identity.clone()) {
            Ok(control) => control,
            Err(error) => {
                plugin_persistence.shutdown(false);
                return Err(HostError::Control(error));
            }
        };
        let startup = queue_runtime_startup(Arc::clone(&state), config.safe_mode);
        let score_watch = super::score_watch::ScoreWatcher::start(&state);
        state.adopt_data_root_lease(lease);
        *state
            .audition_cache_cleanup
            .lock()
            .expect("Host audition cache cleanup lock was poisoned") = Some(audition_cache_cleanup);
        audio_startup.disarm();
        Ok(Self {
            state,
            identity,
            control: Mutex::new(Some(control)),
            startup: Mutex::new(startup),
            plugin_persistence: Mutex::new(Some(plugin_persistence)),
            score_watch: Mutex::new(score_watch.map(Box::new)),
            shutdown_started: AtomicBool::new(false),
            _runtime_state: runtime_state,
        })
    }

    /// Performs the explicit shutdown sequence for the Host once.
    pub fn shutdown(&self) {
        if self.shutdown_started.swap(true, Ordering::AcqRel) {
            return;
        }
        let budget = ShutdownBudget::start();
        self.state.lifecycle.request_shutdown();
        let mut completed = true;
        let output_state = Arc::clone(&self.state);
        let timeout = budget.before_save(SHUTDOWN_STEP_TIMEOUT);
        completed &= run_bounded("output-listeners", timeout, move || {
            output_state.output_listeners.shutdown();
        });
        self.state.audio.lifecycle().cancel_waits_for_shutdown();
        self.state.jobs.cancel_all();
        if let Ok(mut watch) = self.score_watch.lock()
            && let Some(watch) = watch.take()
        {
            let timeout = budget.before_save(SHUTDOWN_STEP_TIMEOUT);
            completed &= run_bounded("score-watch", timeout, move || watch.shutdown());
        }
        if !self
            .state
            .lifecycle
            .close(budget.before_save(SHUTDOWN_STEP_TIMEOUT))
        {
            completed = false;
            tracing::warn!("Host shutdown continued while an accepted operation was still running");
        }
        if !self.state.safe_mode && self.state.audio.lifecycle().sidecar_is_ready() {
            let audio = self.state.audio.lifecycle();
            if let Err(error) = audio.stop_timeline_before_shutdown() {
                tracing::warn!(%error, "playback could not be stopped before shutdown");
            }
            let timeout = budget.before_save(EDITOR_CAPTURE_TIMEOUT);
            if let Err(error) = audio.close_editor_before_shutdown(timeout) {
                tracing::warn!(%error, "plugin editor state could not be captured before shutdown");
            }
            let timeout = budget.before_save(SHUTDOWN_STEP_TIMEOUT);
            if let Err(error) = audio.close_rig_before_shutdown(timeout) {
                tracing::warn!(%error, "rig state could not be captured before shutdown");
            }
        }
        if let Ok(mut persistence) = self.plugin_persistence.lock()
            && let Some(persistence) = persistence.take()
        {
            let timeout = budget.before_exit(SAVE_RESERVE);
            completed &= run_bounded("plugin-state", timeout, move || persistence.shutdown(false));
        }
        self.state.audio.lifecycle().force_shutdown();
        self.state.event_hub.close();
        let jobs = self.state.jobs.clone();
        let timeout = budget.before_exit(SHUTDOWN_STEP_TIMEOUT);
        completed &= run_bounded("background-jobs", timeout, move || {
            jobs.cancel_all_and_wait();
        });
        if let Ok(mut startup) = self.startup.lock()
            && let Some(startup) = startup.take()
        {
            let timeout = budget.before_exit(SHUTDOWN_STEP_TIMEOUT);
            completed &= join_bounded(startup, "runtime-startup", timeout);
        }
        if let Ok(mut control) = self.control.lock()
            && let Some(control) = control.take()
        {
            completed &= control.shutdown();
        }
        if let Err(error) = self.state.project_store.shutdown_cleanup() {
            tracing::warn!(%error, "project cleanup workers could not stop during shutdown");
        }
        if let Err(error) = self.state.library_db.shutdown() {
            tracing::warn!(%error, "library session index could not be flushed during shutdown");
        }
        if let Err(error) = self.state.library_db.checkpoint_truncate() {
            tracing::warn!(%error, "library database checkpoint could not be completed during shutdown");
        }
        if let Ok(mut cleanup) = self.state.audition_cache_cleanup.lock()
            && let Some(cleanup) = cleanup.take()
        {
            cleanup.join();
        }
        if completed {
            self.state.release_data_root_lease();
        } else {
            tracing::warn!("Data Root lease was retained because a shutdown stage timed out");
        }
    }
}

fn run_bounded(
    label: &'static str,
    timeout: Duration,
    task: impl FnOnce() + Send + 'static,
) -> bool {
    let (sender, receiver) = std::sync::mpsc::channel();
    match std::thread::Builder::new()
        .name(format!("riffra-host-{label}-shutdown"))
        .spawn(move || {
            task();
            let _ = sender.send(());
        }) {
        Ok(_) if receiver.recv_timeout(timeout).is_err() => {
            tracing::warn!(stage = label, "shutdown stage timed out");
            false
        }
        Ok(_) => true,
        Err(error) => {
            tracing::warn!(stage = label, %error, "shutdown stage could not start");
            false
        }
    }
}

fn join_bounded(
    handle: std::thread::JoinHandle<()>,
    label: &'static str,
    timeout: Duration,
) -> bool {
    let deadline = Instant::now() + timeout;
    while !handle.is_finished() {
        if Instant::now() >= deadline {
            tracing::warn!(stage = label, "shutdown thread timed out");
            return false;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let _ = handle.join();
    true
}

fn queue_runtime_startup(
    state: Arc<HostState>,
    safe_mode: bool,
) -> Option<std::thread::JoinHandle<()>> {
    if safe_mode {
        state
            .events
            .emit(HostEvent::RuntimeStartupFinished(RuntimeStartupFinished {
                succeeded: false,
            }));
        return None;
    }
    let weak_state = Arc::downgrade(&state);
    std::thread::Builder::new()
        .name("riffra-runtime-startup".into())
        .spawn(move || {
            let Some(state) = weak_state.upgrade() else {
                return;
            };
            let Ok(_lifecycle) = state.lifecycle.enter() else {
                return;
            };
            let audio = &state.audio;
            let _startup = state
                .startup_gate
                .lock()
                .expect("Host startup gate was poisoned");
            let initialized = startup::initialize_runtime(
                &state.audio,
                &state.runtime,
                &state.library_db,
                &state.built_in_instruments,
                || state.capture_startup_target(),
                &state.lifecycle.shutting_down,
            );
            let succeeded = initialized
                .as_ref()
                .is_ok_and(|initialization| initialization.runtime_error.is_none());
            if let Ok(initialization) = &initialized
                && let Some(error) = initialization.runtime_error.as_deref()
            {
                tracing::warn!(error, "shared runtime startup did not complete");
            }
            if let Err(error) = &initialized {
                tracing::warn!(error, "shared runtime startup did not complete");
            }
            audio.lifecycle().emit_status();
            state
                .events
                .emit(HostEvent::RuntimeStartupFinished(RuntimeStartupFinished {
                    succeeded,
                }));
        })
        .map_err(|error| {
            tracing::warn!(error = %error, "shared runtime startup thread could not be created");
        })
        .ok()
}

impl Drop for DawHost {
    fn drop(&mut self) {
        self.shutdown();
    }
}

pub(super) fn default_plugin_root() -> PathBuf {
    #[cfg(windows)]
    {
        PathBuf::from(r"C:\Program Files\Common Files\VST3")
    }
    #[cfg(not(windows))]
    {
        PathBuf::from("/usr/lib/vst3")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use riffra_control::RequestOrigin;
    use riffra_core::new_instance_id;

    #[test]
    fn a_data_root_owned_by_another_host_is_reported_as_data_root_in_use() {
        let data_root = std::env::temp_dir().join(format!(
            "riffra-runtime-in-use-{}-{}",
            std::process::id(),
            new_instance_id()
        ));
        let config = HostConfig {
            data_root: data_root.clone(),
            showcase_resources_root: data_root.clone(),
            built_in_instruments_root: crate::test_support::prepare_built_in_resource_root(
                &data_root,
            ),
            safe_mode: true,
            binaries: RuntimeBinaries::new(
                data_root.join("riffra-engine"),
                data_root.join("sonalloy"),
            ),
        };
        let owner = DawHost::open(config.clone(), Arc::new(crate::NoopHostEventSink)).unwrap();

        let second = DawHost::open(config, Arc::new(crate::NoopHostEventSink));

        assert!(matches!(second, Err(HostError::DataRootInUse)));
        owner.shutdown();
        drop(owner);
        let _ = std::fs::remove_dir_all(data_root);
    }

    #[test]
    fn a_failed_open_releases_the_data_root_lease() {
        // Arrange
        let data_root = std::env::temp_dir().join(format!(
            "riffra-runtime-failed-open-{}-{}",
            std::process::id(),
            new_instance_id()
        ));
        let binaries = RuntimeBinaries::new(
            data_root.join("missing-riffra-engine"),
            data_root.join("missing-sonalloy"),
        );

        // Act
        let failed = DawHost::open(
            HostConfig {
                data_root: data_root.clone(),
                showcase_resources_root: data_root.clone(),
                built_in_instruments_root: data_root.join("missing-instruments"),
                safe_mode: false,
                binaries: binaries.clone(),
            },
            Arc::new(crate::NoopHostEventSink),
        );

        // Assert
        assert!(matches!(failed, Err(HostError::State(_))));
        let host = DawHost::open(
            HostConfig {
                data_root: data_root.clone(),
                showcase_resources_root: data_root.clone(),
                built_in_instruments_root: crate::test_support::prepare_built_in_resource_root(
                    &data_root,
                ),
                safe_mode: false,
                binaries,
            },
            Arc::new(crate::NoopHostEventSink),
        )
        .expect("the failed open must release the Data Root lease");
        host.shutdown();
        drop(host);
        let _ = std::fs::remove_dir_all(data_root);
    }

    #[test]
    fn shutdown_releases_the_data_root_lease_before_the_host_is_dropped() {
        let data_root = std::env::temp_dir().join(format!(
            "riffra-runtime-lease-release-{}-{}",
            std::process::id(),
            new_instance_id()
        ));
        let config = HostConfig {
            data_root: data_root.clone(),
            showcase_resources_root: data_root.clone(),
            built_in_instruments_root: crate::test_support::prepare_built_in_resource_root(
                &data_root,
            ),
            safe_mode: true,
            binaries: RuntimeBinaries::new(
                data_root.join("riffra-engine"),
                data_root.join("sonalloy"),
            ),
        };
        let host = DawHost::open(config.clone(), Arc::new(crate::NoopHostEventSink)).unwrap();

        host.shutdown();

        let reopened = DawHost::open(config, Arc::new(crate::NoopHostEventSink))
            .expect("the Data Root lease must be released by shutdown itself");
        reopened.shutdown();
        drop(reopened);
        drop(host);
        let _ = std::fs::remove_dir_all(data_root);
    }

    #[test]
    fn shutdown_waits_for_inflight_host_operations() {
        let data_root = std::env::temp_dir().join(format!(
            "riffra-runtime-shutdown-gate-{}-{}",
            std::process::id(),
            new_instance_id()
        ));
        let config = HostConfig {
            data_root: data_root.clone(),
            showcase_resources_root: data_root.clone(),
            built_in_instruments_root: crate::test_support::prepare_built_in_resource_root(
                &data_root,
            ),
            safe_mode: false,
            binaries: RuntimeBinaries::new(
                data_root.join("riffra-engine"),
                data_root.join("sonalloy"),
            ),
        };
        let host = Arc::new(DawHost::open(config, Arc::new(crate::NoopHostEventSink)).unwrap());
        let inflight = host
            .state
            .lifecycle
            .enter()
            .expect("Host lifecycle gate was not poisoned");
        let waiting_host = Arc::clone(&host);
        let (waiting_tx, waiting_rx) = std::sync::mpsc::channel();
        let native_wait = std::thread::spawn(move || {
            let _operation = waiting_host.state.lifecycle.enter().unwrap();
            waiting_tx.send(()).unwrap();
            waiting_host
                .state
                .audio
                .lifecycle()
                .wait_for_next_generation(u64::MAX, std::time::Duration::from_secs(45))
        });
        waiting_rx.recv().unwrap();
        let (finished_tx, finished_rx) = std::sync::mpsc::channel();
        let shutdown_host = Arc::clone(&host);
        let shutdown_thread = std::thread::spawn(move || {
            shutdown_host.shutdown();
            finished_tx.send(()).unwrap();
        });

        assert!(
            finished_rx
                .recv_timeout(std::time::Duration::from_millis(50))
                .is_err()
        );
        drop(inflight);
        assert!(
            finished_rx
                .recv_timeout(std::time::Duration::from_secs(1))
                .is_ok()
        );
        shutdown_thread.join().unwrap();
        assert!(matches!(
            native_wait.join().unwrap(),
            Err(riffra_engine::NativeAudioError::ShuttingDown)
        ));
        drop(host);
        let _ = std::fs::remove_dir_all(data_root);
    }

    #[test]
    fn normal_host_publishes_canonical_state_before_projection_status() {
        let data_root = std::env::temp_dir().join(format!(
            "riffra-runtime-event-order-{}-{}",
            std::process::id(),
            new_instance_id()
        ));
        let config = HostConfig {
            data_root: data_root.clone(),
            showcase_resources_root: data_root.clone(),
            built_in_instruments_root: crate::test_support::prepare_built_in_resource_root(
                &data_root,
            ),
            safe_mode: false,
            binaries: RuntimeBinaries::new(
                data_root.join("missing-riffra-engine"),
                data_root.join("missing-sonalloy"),
            ),
        };
        let host = DawHost::open(config, Arc::new(crate::NoopHostEventSink)).unwrap();
        let expected_project_id = host.bootstrap().unwrap().project_state.active_project_id;
        let events = host
            .state
            .subscribe_events()
            .expect("Host event subscription should be available");

        let response = host.dispatch_control(
            ControlRequest::new(
                "track-add",
                RequestOrigin::Agent,
                "track.add",
                serde_json::json!({"name": "Synth", "kind": "instrument"}),
            )
            .with_expected_project_id(expected_project_id),
        );
        assert!(response.ok);

        let mut canonical_index = None;
        let mut projection_index = None;
        for index in 0..16 {
            let event =
                crate::events::tests::recv_timeout(&events, std::time::Duration::from_secs(1))
                    .expect("Host should publish the mutation events");
            if event.event == "canonical-state-changed"
                && event.payload["sequence"].as_u64() == Some(1)
            {
                canonical_index = Some(index);
            }
            if event.event == "runtime-projection-status"
                && event.payload["targetProjectionSequence"].as_u64() == Some(1)
            {
                projection_index = Some(index);
                break;
            }
        }

        assert!(
            canonical_index.is_some_and(|canonical| {
                projection_index.is_some_and(|projection| canonical < projection)
            }),
            "canonical state must be published before projection status"
        );

        host.shutdown();
        drop(host);
        let _ = std::fs::remove_dir_all(data_root);
    }

    #[test]
    fn lifecycle_operations_are_rejected_after_shutdown() {
        let data_root = std::env::temp_dir().join(format!(
            "riffra-runtime-lifecycle-{}-{}",
            std::process::id(),
            new_instance_id()
        ));
        let config = HostConfig {
            data_root: data_root.clone(),
            showcase_resources_root: data_root.clone(),
            built_in_instruments_root: crate::test_support::prepare_built_in_resource_root(
                &data_root,
            ),
            safe_mode: true,
            binaries: RuntimeBinaries::new(
                data_root.join("riffra-engine"),
                data_root.join("sonalloy"),
            ),
        };
        let host = DawHost::open(config, Arc::new(crate::NoopHostEventSink)).unwrap();

        assert!(
            host.dispatch_control(ControlRequest::new(
                "before",
                RequestOrigin::Agent,
                "host.status",
                serde_json::json!({})
            ))
            .ok
        );
        host.shutdown();
        let response = host.dispatch_control(ControlRequest::new(
            "after",
            RequestOrigin::Agent,
            "host.status",
            serde_json::json!({}),
        ));
        assert_eq!(response.error.unwrap().code, ErrorCode::HostUnavailable);

        drop(host);
        let _ = std::fs::remove_dir_all(data_root);
    }
}
