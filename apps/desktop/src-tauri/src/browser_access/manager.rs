//! Browser access state, publication, and web process supervision.

use super::BrowserAccessState;
use super::failure::BrowserAccessFailure;
use super::state::BrowserAccessMode;
use super::store::BrowserAccessStore;
use super::tailscale::{ServePort, Tailscale, TailscaleDevice, TailscaleOperations};
use super::web_process::{RunningWeb, WebLaunch, WebLauncher, WebProcessLauncher};
use crate::host_connection::NativeCommandError;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;

/// A published browser access session; present exactly while the mode is `On`.
struct ActiveSession {
    device: TailscaleDevice,
    web: Arc<dyn RunningWeb>,
    port: u16,
}

struct Inner {
    revision: u64,
    port: u16,
    access: BrowserAccessMode,
    generation: u64,
    active: Option<ActiveSession>,
    changing_port: bool,
    shutting_down: bool,
}

impl Inner {
    fn snapshot(&self) -> BrowserAccessState {
        BrowserAccessState {
            revision: self.revision,
            port: self.port,
            access: self.access.clone(),
        }
    }
}

/// Why a start did not reach `On`.
enum StartInterruption {
    Shutdown,
    Failed(BrowserAccessFailure),
}

impl From<BrowserAccessFailure> for StartInterruption {
    fn from(failure: BrowserAccessFailure) -> Self {
        Self::Failed(failure)
    }
}

/// Owns the browser access state, the Tailscale publication, and the web process.
pub(crate) struct BrowserAccessManager {
    tailscale: Arc<dyn TailscaleOperations>,
    launcher: Arc<dyn WebLauncher>,
    store: BrowserAccessStore,
    on_state_change: Box<dyn Fn(&BrowserAccessState) + Send + Sync>,
    inner: Mutex<Inner>,
    changed: Condvar,
}

impl BrowserAccessManager {
    /// Creates the manager with browser access off. Its settings are kept in
    /// `data_directory`, and `on_state_change` hears of every state change.
    pub(crate) fn open(
        riffra_binary: PathBuf,
        web_root: PathBuf,
        data_directory: PathBuf,
        on_state_change: impl Fn(&BrowserAccessState) + Send + Sync + 'static,
    ) -> Arc<Self> {
        Self::new(
            Arc::new(Tailscale),
            Arc::new(WebProcessLauncher::new(riffra_binary, web_root)),
            BrowserAccessStore::new(data_directory),
            on_state_change,
        )
    }

    fn new(
        tailscale: Arc<dyn TailscaleOperations>,
        launcher: Arc<dyn WebLauncher>,
        store: BrowserAccessStore,
        on_state_change: impl Fn(&BrowserAccessState) + Send + Sync + 'static,
    ) -> Arc<Self> {
        let port = store.port();
        Arc::new(Self {
            tailscale,
            launcher,
            store,
            on_state_change: Box::new(on_state_change),
            inner: Mutex::new(Inner {
                revision: 0,
                port,
                access: BrowserAccessMode::Off,
                generation: 0,
                active: None,
                changing_port: false,
                shutting_down: false,
            }),
            changed: Condvar::new(),
        })
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner
            .lock()
            .expect("Browser access state lock was poisoned")
    }

    /// Moves to `access`, wakes waiting operations, and reports the change
    /// after releasing the lock.
    fn transition(
        &self,
        mut inner: MutexGuard<'_, Inner>,
        access: BrowserAccessMode,
        device: Option<&TailscaleDevice>,
    ) -> BrowserAccessState {
        inner.access = access;
        inner.revision += 1;
        let state = inner.snapshot();
        self.changed.notify_all();
        drop(inner);
        log_state_change(&state, device);
        (self.on_state_change)(&state);
        state
    }

    fn wait_for_change<'a>(&self, inner: MutexGuard<'a, Inner>) -> MutexGuard<'a, Inner> {
        self.changed
            .wait(inner)
            .expect("Browser access state lock was poisoned")
    }

    /// Returns the current browser access state.
    pub(crate) fn state(&self) -> BrowserAccessState {
        self.lock().snapshot()
    }

    /// Changes and saves the port that browsers open, clearing a past failure.
    ///
    /// # Errors
    /// Fails when the port is 0, browser access is not off, the Desktop is
    /// shutting down, or the port cannot be saved.
    pub(crate) fn set_port(&self, port: u16) -> Result<BrowserAccessState, NativeCommandError> {
        if port == 0 {
            return Err(NativeCommandError::invalid_request(
                "Browser access port must not be 0.",
            ));
        }
        let mut inner = self.lock();
        let rejection = match &inner.access {
            _ if inner.shutting_down => Some("Browser access is shutting down."),
            _ if inner.changing_port => Some("Browser access port is being changed."),
            BrowserAccessMode::Off | BrowserAccessMode::Failed { .. } => None,
            BrowserAccessMode::Starting
            | BrowserAccessMode::On { .. }
            | BrowserAccessMode::Stopping => Some("Browser access must be off to change its port."),
        };
        if let Some(message) = rejection {
            return Err(NativeCommandError::invalid_request(message));
        }
        inner.changing_port = true;
        drop(inner);

        let saved = self.store.save_port(port);
        let mut inner = self.lock();
        inner.changing_port = false;
        if let Err(error) = saved {
            self.changed.notify_all();
            return Err(NativeCommandError::command_failed(format!(
                "Browser access port could not be saved: {error}"
            )));
        }
        inner.port = port;
        Ok(self.transition(inner, BrowserAccessMode::Off, None))
    }

    /// Leaves browser access for `version`, which replaces this one, to turn on
    /// again if it is on now. A failure never holds up the update.
    pub(crate) fn record_resume(&self, version: &str) {
        if !matches!(self.state().access, BrowserAccessMode::On { .. }) {
            return;
        }
        if let Err(error) = self.store.save_resume(version) {
            tracing::warn!(%error, "browser access will stay off after the update");
        }
    }

    /// Returns whether the version before an update left browser access to be
    /// turned on again, and forgets it.
    pub(crate) fn take_resume(&self) -> bool {
        self.store.take_resume().unwrap_or_else(|error| {
            tracing::warn!(%error, "browser access will stay off after the update");
            false
        })
    }

    /// Starts browser access and waits until it is on or has failed.
    ///
    /// # Errors
    /// Fails when browser access is on, another operation is running, or the
    /// Desktop is shutting down.
    pub(crate) fn start(
        self: &Arc<Self>,
        host_instance_id: Option<String>,
    ) -> Result<BrowserAccessState, NativeCommandError> {
        let mut inner = self.lock();
        let rejection = match &inner.access {
            _ if inner.shutting_down => Some("Browser access is shutting down."),
            _ if inner.changing_port => Some("Browser access port is being changed."),
            BrowserAccessMode::Off | BrowserAccessMode::Failed { .. } => None,
            BrowserAccessMode::Starting => Some("Browser access is already starting."),
            BrowserAccessMode::On { .. } => Some("Browser access is already on."),
            BrowserAccessMode::Stopping => Some("Browser access is stopping."),
        };
        if let Some(message) = rejection {
            return Err(NativeCommandError::invalid_request(message));
        }
        let port = inner.port;
        inner.generation += 1;
        let generation = inner.generation;
        self.transition(inner, BrowserAccessMode::Starting, None);

        let Some(instance_id) = host_instance_id else {
            return Ok(self.finish_interrupted(BrowserAccessFailure::HostNotConnected.into(), None));
        };
        let device = match self.tailscale.device() {
            Ok(device) => device,
            Err(failure) => return Ok(self.finish_interrupted(failure.into(), None)),
        };
        let web = match self.open_session(generation, instance_id, &device, port) {
            Ok(web) => web,
            Err(interruption) => return Ok(self.finish_interrupted(interruption, Some(&device))),
        };
        let on = BrowserAccessMode::On {
            url: device.url(port),
            login: device.login.clone(),
        };
        let session = ActiveSession { device, web, port };
        let mut inner = self.lock();
        if inner.shutting_down {
            drop(inner);
            return Ok(self.close(session, BrowserAccessMode::Off));
        }
        inner.active = Some(session);
        Ok(self.transition(inner, on, None))
    }

    /// Starts `riffra web` and publishes it, undoing both when either fails.
    fn open_session(
        self: &Arc<Self>,
        generation: u64,
        instance_id: String,
        device: &TailscaleDevice,
        port: u16,
    ) -> Result<Arc<dyn RunningWeb>, StartInterruption> {
        self.ensure_running()?;
        let status = self.tailscale.serve_port(&device.hostname, port)?;
        if status == ServePort::InUse {
            return Err(BrowserAccessFailure::PortInUse(port).into());
        }
        self.ensure_running()?;
        let web = self.launcher.launch(&WebLaunch {
            instance_id,
            origin: device.url(port),
            login: device.login.clone(),
        })?;
        self.watch(generation, Arc::clone(&web));
        if status == ServePort::Unused
            && let Err(interruption) = self.publish(device, port)
        {
            web.stop();
            return Err(interruption);
        }
        Ok(web)
    }

    fn publish(&self, device: &TailscaleDevice, port: u16) -> Result<(), StartInterruption> {
        self.ensure_running()?;
        let published = self.tailscale.publish(port).and_then(|()| {
            match self.tailscale.serve_port(&device.hostname, port)? {
                ServePort::Riffra => Ok(()),
                ServePort::Unused => Err(BrowserAccessFailure::TailscaleFailed(format!(
                    "port {port} was not published"
                ))),
                ServePort::InUse => Err(BrowserAccessFailure::PortInUse(port)),
            }
        });
        // A command that failed or timed out may still have published the port.
        if let Err(failure) = published {
            self.withdraw(device, port)?;
            return Err(failure.into());
        }
        Ok(())
    }

    fn ensure_running(&self) -> Result<(), StartInterruption> {
        if self.lock().shutting_down {
            Err(StartInterruption::Shutdown)
        } else {
            Ok(())
        }
    }

    fn finish_interrupted(
        &self,
        interruption: StartInterruption,
        device: Option<&TailscaleDevice>,
    ) -> BrowserAccessState {
        let access = match interruption {
            StartInterruption::Shutdown => BrowserAccessMode::Off,
            StartInterruption::Failed(failure) => failure.into(),
        };
        self.transition(self.lock(), access, device)
    }

    /// Stops browser access and waits until the publication and `riffra web`
    /// are gone.
    ///
    /// # Errors
    /// Fails when browser access is not on or the Desktop is shutting down.
    pub(crate) fn stop(&self) -> Result<BrowserAccessState, NativeCommandError> {
        let inner = self.lock();
        if inner.shutting_down {
            return Err(NativeCommandError::invalid_request(
                "Browser access is shutting down.",
            ));
        }
        let session = self
            .begin_closing(inner)
            .ok_or_else(|| NativeCommandError::invalid_request("Browser access is not on."))?;
        Ok(self.close(session, BrowserAccessMode::Off))
    }

    /// Stops browser access for good: waits for a running operation, closes the
    /// session, and rejects later starts.
    pub(crate) fn shutdown(&self) {
        let mut inner = self.lock();
        inner.shutting_down = true;
        self.changed.notify_all();
        while matches!(
            inner.access,
            BrowserAccessMode::Starting | BrowserAccessMode::Stopping
        ) || inner.changing_port
        {
            inner = self.wait_for_change(inner);
        }
        if let Some(session) = self.begin_closing(inner) {
            self.close(session, BrowserAccessMode::Off);
        }
    }

    /// Takes the active session and moves to `Stopping`, which excludes every
    /// other operation until [`Self::close`] finishes.
    fn begin_closing(&self, mut inner: MutexGuard<'_, Inner>) -> Option<ActiveSession> {
        let session = inner.active.take()?;
        self.transition(inner, BrowserAccessMode::Stopping, None);
        Some(session)
    }

    fn close(&self, session: ActiveSession, closed: BrowserAccessMode) -> BrowserAccessState {
        let withdrawn = self.withdraw(&session.device, session.port);
        session.web.stop();
        let access = match withdrawn {
            Ok(()) => closed,
            Err(failure) => failure.into(),
        };
        self.transition(self.lock(), access, Some(&session.device))
    }

    /// Removes the publication when the port still holds Riffra's.
    fn withdraw(&self, device: &TailscaleDevice, port: u16) -> Result<(), BrowserAccessFailure> {
        let withdrawn = self
            .tailscale
            .serve_port(&device.hostname, port)
            .and_then(|status| match status {
                ServePort::Riffra => self.tailscale.withdraw(port),
                ServePort::Unused | ServePort::InUse => Ok(()),
            });
        withdrawn.map_err(|error| {
            tracing::warn!(
                reason = %device.redact(&error.to_string()),
                "browser access publication could not be withdrawn"
            );
            BrowserAccessFailure::WithdrawFailed(port)
        })
    }

    /// Reports an exit of `web` that no operation asked for.
    fn watch(self: &Arc<Self>, generation: u64, web: Arc<dyn RunningWeb>) {
        let manager = Arc::clone(self);
        thread::spawn(move || {
            let last_line = web.wait_for_exit();
            manager.handle_exit(generation, last_line);
        });
    }

    fn handle_exit(&self, generation: u64, last_line: Option<String>) {
        let mut inner = self.lock();
        while inner.generation == generation
            && matches!(inner.access, BrowserAccessMode::Starting)
            && !inner.shutting_down
        {
            inner = self.wait_for_change(inner);
        }
        if inner.generation != generation || inner.shutting_down {
            return;
        }
        if let Some(session) = self.begin_closing(inner) {
            let reason = last_line.unwrap_or_else(|| "riffra web exited".into());
            self.close(session, BrowserAccessFailure::WebStopped(reason).into());
        }
    }
}

fn log_state_change(state: &BrowserAccessState, device: Option<&TailscaleDevice>) {
    if let BrowserAccessMode::Failed { reason } = &state.access {
        let reason = match device {
            Some(device) => device.redact(reason),
            None => reason.clone(),
        };
        tracing::warn!(
            revision = state.revision,
            mode = state.access.name(),
            reason = %reason,
            "Browser access state changed"
        );
    } else {
        tracing::info!(
            revision = state.revision,
            mode = state.access.name(),
            "Browser access state changed"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Barrier;

    const TEST_HOSTNAME: &str = "studio.example.test";
    const TEST_LOGIN: &str = "tester@example.test";

    struct Gate {
        entered: Barrier,
        release: Barrier,
    }

    fn gate() -> Arc<Gate> {
        Arc::new(Gate {
            entered: Barrier::new(2),
            release: Barrier::new(2),
        })
    }

    struct FakeTailscale {
        port: Mutex<ServePort>,
        publish_result: Result<(), BrowserAccessFailure>,
        publish_gate: Option<Arc<Gate>>,
        published_ports: Mutex<Vec<u16>>,
    }

    fn fake_tailscale(
        port: ServePort,
        publish_result: Result<(), BrowserAccessFailure>,
        publish_gate: Option<Arc<Gate>>,
    ) -> Arc<FakeTailscale> {
        Arc::new(FakeTailscale {
            port: Mutex::new(port),
            publish_result,
            publish_gate,
            published_ports: Mutex::new(Vec::new()),
        })
    }

    impl FakeTailscale {
        fn port(&self) -> ServePort {
            *self.port.lock().expect("tailscale lock was poisoned")
        }

        fn published_ports(&self) -> Vec<u16> {
            self.published_ports
                .lock()
                .expect("tailscale lock was poisoned")
                .clone()
        }
    }

    impl TailscaleOperations for FakeTailscale {
        fn device(&self) -> Result<TailscaleDevice, BrowserAccessFailure> {
            Ok(TailscaleDevice {
                hostname: TEST_HOSTNAME.into(),
                login: TEST_LOGIN.into(),
            })
        }

        fn serve_port(
            &self,
            _hostname: &str,
            _port: u16,
        ) -> Result<ServePort, BrowserAccessFailure> {
            Ok(self.port())
        }

        fn publish(&self, port: u16) -> Result<(), BrowserAccessFailure> {
            self.published_ports
                .lock()
                .expect("tailscale lock was poisoned")
                .push(port);
            if let Some(gate) = &self.publish_gate {
                gate.entered.wait();
                gate.release.wait();
            }
            *self.port.lock().expect("tailscale lock was poisoned") = ServePort::Riffra;
            self.publish_result.clone()
        }

        fn withdraw(&self, _port: u16) -> Result<(), BrowserAccessFailure> {
            *self.port.lock().expect("tailscale lock was poisoned") = ServePort::Unused;
            Ok(())
        }
    }

    #[derive(Default)]
    struct FakeWeb {
        exited: Mutex<bool>,
        changed: Condvar,
    }

    impl FakeWeb {
        fn stopped(&self) -> bool {
            *self.exited.lock().unwrap()
        }
    }

    impl RunningWeb for FakeWeb {
        fn wait_for_exit(&self) -> Option<String> {
            let exited = self.exited.lock().unwrap();
            drop(self.changed.wait_while(exited, |exited| !*exited).unwrap());
            None
        }

        fn stop(&self) {
            *self.exited.lock().unwrap() = true;
            self.changed.notify_all();
        }
    }

    #[derive(Default)]
    struct FakeLauncher {
        launched: Mutex<Vec<Arc<FakeWeb>>>,
    }

    impl FakeLauncher {
        fn web(&self, index: usize) -> Arc<FakeWeb> {
            Arc::clone(&self.launched.lock().expect("launcher lock was poisoned")[index])
        }
    }

    impl WebLauncher for FakeLauncher {
        fn launch(&self, _launch: &WebLaunch) -> Result<Arc<dyn RunningWeb>, BrowserAccessFailure> {
            let web = Arc::new(FakeWeb::default());
            self.launched
                .lock()
                .expect("launcher lock was poisoned")
                .push(Arc::clone(&web));
            let running: Arc<dyn RunningWeb> = web;
            Ok(running)
        }
    }

    fn make_manager(
        tailscale: Arc<FakeTailscale>,
    ) -> (Arc<BrowserAccessManager>, Arc<FakeLauncher>) {
        make_manager_in(tailscale, PathBuf::new())
    }

    fn make_manager_in(
        tailscale: Arc<FakeTailscale>,
        data_directory: PathBuf,
    ) -> (Arc<BrowserAccessManager>, Arc<FakeLauncher>) {
        let launcher = Arc::new(FakeLauncher::default());
        let manager = BrowserAccessManager::new(
            tailscale,
            Arc::clone(&launcher) as Arc<dyn WebLauncher>,
            BrowserAccessStore::new(data_directory),
            |_| {},
        );
        (manager, launcher)
    }

    #[test]
    fn publish_failure_stops_web_and_reports_failed() {
        // Arrange
        let tailscale = fake_tailscale(
            ServePort::Unused,
            Err(BrowserAccessFailure::PublishTimedOut),
            None,
        );
        let (manager, launcher) = make_manager(Arc::clone(&tailscale));

        // Act
        let state = manager.start(Some("host-1".into())).unwrap();

        // Assert
        assert_eq!(
            state.access,
            BrowserAccessMode::Failed {
                reason: "Tailscale did not finish publishing. Check that Serve is allowed for your tailnet."
                    .into(),
            }
        );
        assert!(launcher.web(0).stopped());
        assert_eq!(tailscale.port(), ServePort::Unused);
    }

    #[test]
    fn an_old_generation_exit_does_not_change_a_restarted_session() {
        // Arrange
        let tailscale = fake_tailscale(ServePort::Unused, Ok(()), None);
        let (manager, _) = make_manager(Arc::clone(&tailscale));
        manager.start(Some("host-1".into())).unwrap();
        let first_generation = manager.lock().generation;
        manager.stop().unwrap();
        let restarted = manager.start(Some("host-1".into())).unwrap();

        // Act
        manager.handle_exit(first_generation, Some("old crash".into()));

        // Assert
        assert!(matches!(restarted.access, BrowserAccessMode::On { .. }));
        assert_eq!(manager.state(), restarted);
        assert_eq!(tailscale.port(), ServePort::Riffra);
        manager.stop().unwrap();
    }

    #[test]
    fn shutdown_during_start_leaves_no_process_or_publication() {
        // Arrange
        let gate = gate();
        let tailscale = fake_tailscale(ServePort::Unused, Ok(()), Some(Arc::clone(&gate)));
        let (manager, launcher) = make_manager(Arc::clone(&tailscale));
        let starting = {
            let manager = Arc::clone(&manager);
            thread::spawn(move || manager.start(Some("host-1".into())))
        };
        gate.entered.wait();
        let shutting_down = {
            let manager = Arc::clone(&manager);
            thread::spawn(move || manager.shutdown())
        };
        {
            let mut inner = manager.lock();
            while !inner.shutting_down {
                inner = manager
                    .changed
                    .wait(inner)
                    .expect("Browser access state lock was poisoned");
            }
        }

        // Act
        gate.release.wait();
        let started = starting.join().unwrap().unwrap();
        shutting_down.join().unwrap();

        // Assert
        assert_eq!(started.access, BrowserAccessMode::Off);
        assert_eq!(manager.state().access, BrowserAccessMode::Off);
        assert!(launcher.web(0).stopped());
        assert_eq!(tailscale.port(), ServePort::Unused);
    }

    #[test]
    fn a_changed_port_is_kept_for_later_publications_and_refused_while_on() {
        // Arrange
        let directory = std::env::temp_dir().join(format!(
            "riffra-browser-access-{}",
            riffra_core::new_instance_id()
        ));
        let tailscale = fake_tailscale(ServePort::Unused, Ok(()), None);
        let (manager, _) = make_manager_in(Arc::clone(&tailscale), directory.clone());

        // Act
        let changed = manager.set_port(9000).unwrap();
        let started = manager.start(Some("host-1".into())).unwrap();
        let refused = manager.set_port(9001);
        manager.stop().unwrap();
        let (reopened, _) = make_manager_in(Arc::clone(&tailscale), directory.clone());

        // Assert
        assert_eq!(changed.port, 9000);
        assert!(matches!(
            started.access,
            BrowserAccessMode::On { url, .. } if url.ends_with(":9000")
        ));
        assert_eq!(tailscale.published_ports(), [9000]);
        assert_eq!(refused.unwrap_err().code, "invalidRequest");
        assert_eq!(reopened.state().port, 9000);
        std::fs::remove_dir_all(directory).unwrap();
    }
}
