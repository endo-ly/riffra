use super::*;
use crate::model::RuntimeStartupFinished;
use crate::runtime::RuntimeReconciler;
use std::time::{Duration, Instant};

/// Upper bound for every blocking stage of the shutdown sequence, so a stuck
/// background thread can never keep the Host process or its Data Root lease
/// alive.
const SHUTDOWN_JOIN_TIMEOUT: Duration = Duration::from_secs(10);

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
    /// Stops new operations and waits a bounded time for accepted work to
    /// drain. Waiting entrants acquire the lock to reject shutdown before
    /// their threads are joined.
    fn close(&self) -> bool {
        self.request_shutdown();
        let deadline = Instant::now() + SHUTDOWN_JOIN_TIMEOUT;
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
        let project_store = ProjectStore::new(&config.data_root);
        let built_in_instruments =
            crate::instrument::BuiltInInstrumentCatalog::load(&config.built_in_instruments_root)
                .map_err(HostError::State)?;
        let initialized = project_store
            .initialize()
            .map_err(|error| HostError::Session(error.to_string()))?;
        let preferences = load_or_default(&config.data_root).map_err(HostError::State)?;
        let event_hub = HostEventHub::new(events);
        let events: SharedHostEventSink = event_hub.clone();
        let audio = if config.safe_mode {
            AudioSupervisor::offline_with_events(
                "Safe Mode is active; native audio, MIDI, and external plugins remain isolated",
                Arc::clone(&events),
            )
        } else {
            AudioSupervisor::start(
                &config.binaries,
                preferences.clone(),
                Arc::clone(&events),
                Some(crate::audio::crash_breadcrumb_path(&config.data_root)),
            )
        };
        let audio = Arc::new(audio);
        let runtime_events = Arc::clone(&events);
        let projection_audio = Arc::clone(&audio);
        let runtime = match RuntimeReconciler::with_status_listener(
            Arc::clone(&audio),
            Arc::new(move |status| {
                if let (Some(started), Some(completed)) =
                    (status.started_at_ms, status.completed_at_ms)
                {
                    projection_audio.record_projection_duration(completed.saturating_sub(started));
                }
                runtime_events.emit(HostEvent::RuntimeProjectionStatus(status));
            }),
        ) {
            Ok(runtime) => Arc::new(runtime),
            Err(error) => {
                audio.force_shutdown();
                return Err(HostError::State(error.to_string()));
            }
        };
        let project = super::open_project::ProjectCell::new(
            super::open_project::OpenProject::initialized(initialized),
        );
        let state = Arc::new(HostState {
            score_sync: Mutex::new(super::state::initial_score_sync(&project.read().canonical)),
            lease: Mutex::new(Some(lease)),
            identity: identity.clone(),
            data_root: config.data_root.clone(),
            project,
            audio: (*audio).clone(),
            safe_mode: config.safe_mode,
            project_store,
            runtime,
            built_in_instruments: Arc::new(built_in_instruments),
            showcase_resources_root: config.showcase_resources_root.clone(),
            events,
            event_hub,
            binaries: config.binaries.clone(),
            render_worker: render::RenderWorker::new(config.binaries.render.clone()),
            jobs: JobRegistry::default(),
            audio_preferences: Mutex::new(preferences.clone()),
            startup_gate: Mutex::new(()),
            lifecycle: HostLifecycle::new(),
            shutdown_requested: AtomicBool::new(false),
            plugin_persistence_commands: Mutex::new(None),
            rig: Mutex::new(super::rig::RigHost::new(&config.data_root)),
        });
        if let Err(error) = audio.set_restart_preferences(preferences) {
            audio.force_shutdown();
            return Err(HostError::State(error.to_string()));
        }
        let host_for_restart = Arc::downgrade(&state);
        if let Err(error) =
            audio.set_runtime_restart_handler(Arc::new(move |runtime_audio, generation| {
                let Some(host) = host_for_restart.upgrade() else {
                    return;
                };
                if let Err(error) = host.reproject_after_audio_device_change() {
                    tracing::warn!(generation, error = %error, "audio runtime graph restoration failed after sidecar restart");
                    return;
                }
                if let Err(error) = runtime_audio.set_engine_transition_mute(false) {
                    tracing::warn!(generation, error = %error, "audio engine transition could not be completed after sidecar restart");
                }
            }))
        {
            audio.force_shutdown();
            return Err(HostError::State(error.to_string()));
        }
        if let Ok(canonical) = state.canonical() {
            library::index::refresh(
                &state.data_root,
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
                plugin_persistence.shutdown();
                audio.force_shutdown();
                return Err(HostError::Control(error));
            }
        };
        let startup = queue_runtime_startup(Arc::clone(&state), config.safe_mode);
        let score_watch = super::score_watch::ScoreWatcher::start(&state);
        Ok(Self {
            state,
            identity,
            control: Mutex::new(Some(control)),
            startup: Mutex::new(startup),
            plugin_persistence: Mutex::new(Some(plugin_persistence)),
            score_watch: Mutex::new(score_watch),
        })
    }

    /// Performs the explicit shutdown sequence for the Host.
    ///
    /// The canonical control endpoint is removed only after every bounded wait
    /// has completed, and the Data Root lease is released last so a piece of
    /// background work can never leave the root locked without its endpoint.
    pub fn shutdown(&self) {
        self.state.lifecycle.request_shutdown();
        self.shutdown_score_watcher();
        self.state.audio.cancel_waits_for_shutdown();
        if !self.state.lifecycle.close() {
            tracing::warn!("Host shutdown continued while an accepted operation was still running");
        }
        if !self.state.safe_mode && self.state.audio.sidecar_is_ready() {
            if let Err(error) = self
                .state
                .audio
                .stop_timeline_before_shutdown()
                .and_then(|()| {
                    self.state
                        .audio
                        .close_editor_before_shutdown(std::time::Duration::from_secs(30))
                })
            {
                tracing::warn!(%error, "plugin editor state could not be captured before shutdown");
            }
            if let Err(error) = self.state.audio.close_rig_before_shutdown() {
                tracing::warn!(%error, "rig state could not be captured before shutdown");
            }
        }
        self.state.audio.force_shutdown();
        if let Ok(mut persistence) = self.plugin_persistence.lock()
            && let Some(persistence) = persistence.take()
        {
            persistence.shutdown();
        }
        self.state.event_hub.close();
        self.state.jobs.cancel_all();
        self.join_background_jobs();
        self.join_startup();
        if let Ok(mut control) = self.control.lock()
            && let Some(control) = control.take()
        {
            control.shutdown();
        }
        self.state.release_data_root_lease();
    }

    /// Joins the Score watcher off-thread so a rebuild stuck in a native
    /// projection wait cannot block shutdown forever.
    fn shutdown_score_watcher(&self) {
        let Ok(mut watch) = self.score_watch.lock() else {
            return;
        };
        let Some(watch) = watch.take() else {
            return;
        };
        let (sender, receiver) = std::sync::mpsc::channel();
        match std::thread::Builder::new()
            .name("riffra-host-score-watch-shutdown".into())
            .spawn(move || {
                watch.shutdown();
                let _ = sender.send(());
            }) {
            Ok(_) => {
                if receiver.recv_timeout(SHUTDOWN_JOIN_TIMEOUT).is_err() {
                    tracing::warn!("Score watcher did not stop before Host shutdown finished");
                }
            }
            Err(error) => tracing::warn!(%error, "Score watcher shutdown could not run"),
        }
    }

    /// Waits for cancelled background jobs with a bounded deadline.
    fn join_background_jobs(&self) {
        let jobs = self.state.jobs.clone();
        let (sender, receiver) = std::sync::mpsc::channel();
        match std::thread::Builder::new()
            .name("riffra-host-job-shutdown".into())
            .spawn(move || {
                jobs.cancel_all_and_wait();
                let _ = sender.send(());
            }) {
            Ok(_) => {
                if receiver.recv_timeout(SHUTDOWN_JOIN_TIMEOUT).is_err() {
                    tracing::warn!("background jobs did not stop before Host shutdown finished");
                }
            }
            Err(error) => tracing::warn!(%error, "background job shutdown could not run"),
        }
    }

    fn join_startup(&self) {
        let Ok(mut startup) = self.startup.lock() else {
            return;
        };
        let Some(startup) = startup.take() else {
            return;
        };
        let deadline = Instant::now() + SHUTDOWN_JOIN_TIMEOUT;
        while !startup.is_finished() {
            if Instant::now() >= deadline {
                tracing::warn!("runtime startup did not finish before Host shutdown finished");
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = startup.join();
    }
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
                &state.data_root,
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
            audio.emit_status();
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
    use riffra_control::{RequestOrigin, new_instance_id};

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
                data_root.join("riffra-audio"),
                data_root.join("riffra-plugin-scan"),
                data_root.join("riffra-render"),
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
                data_root.join("riffra-audio"),
                data_root.join("riffra-plugin-scan"),
                data_root.join("riffra-render"),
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
                data_root.join("riffra-audio"),
                data_root.join("riffra-plugin-scan"),
                data_root.join("riffra-render"),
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
            Err(crate::NativeAudioError::ShuttingDown)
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
                data_root.join("missing-riffra-audio"),
                data_root.join("missing-riffra-plugin-scan"),
                data_root.join("missing-riffra-render"),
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
            let event = events
                .recv_timeout(std::time::Duration::from_secs(1))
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
                data_root.join("riffra-audio"),
                data_root.join("riffra-plugin-scan"),
                data_root.join("riffra-render"),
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
