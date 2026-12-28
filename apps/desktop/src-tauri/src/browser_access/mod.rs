//! Browser access publication state and lifecycle.

use crate::host_connection::NativeCommandError;
use gateway::{BrowserAccessGateway, RunningWeb, WebGateway, WebLaunch};
use serde::Serialize;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use tailscale::{Port8447, Tailscale, TailscaleDevice, TailscaleOperations};
use tauri::{AppHandle, Emitter};
use thiserror::Error;
use ts_rs::TS;

const BROWSER_ACCESS_PORT: u16 = 8447;
const BROWSER_ACCESS_PROXY: &str = "http://127.0.0.1:4820";

mod gateway;
mod tailscale;

pub(crate) mod commands;
pub(crate) mod resume;

/// The current browser access mode and the values the user sees.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(tag = "mode", rename_all = "camelCase")]
pub enum BrowserAccessMode {
    Off,
    Starting,
    On { url: String, login: String },
    Stopping,
    Failed { reason: String },
}

impl BrowserAccessMode {
    fn name(&self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Starting => "starting",
            Self::On { .. } => "on",
            Self::Stopping => "stopping",
            Self::Failed { .. } => "failed",
        }
    }
}

/// A browser access mode together with the revision of its latest change.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct BrowserAccessState {
    pub revision: u64,
    pub access: BrowserAccessMode,
}

#[derive(Clone, Debug, PartialEq, Eq, Error)]
enum BrowserAccessFailure {
    #[error("Tailscale is not installed.")]
    TailscaleNotInstalled,
    #[error("Tailscale is not connected. Sign in to Tailscale, then try again.")]
    TailscaleNotConnected,
    #[error("This computer is a tagged Tailscale device and has no user to allow.")]
    TaggedDevice,
    #[error("Turn on HTTPS certificates in the Tailscale admin console, then try again.")]
    HttpsDisabled,
    #[error("Port 8447 is already used by another Tailscale Serve service.")]
    PortInUse,
    #[error("Tailscale did not finish publishing. Check that Serve is allowed for your tailnet.")]
    PublishTimedOut,
    #[error("Browser access stopped: {0}")]
    WebStopped(String),
    #[error(
        "Browser access stopped, but port 8447 is still published. Run: tailscale serve --https=8447 off"
    )]
    WithdrawFailed,
    #[error("Tailscale reported an error: {0}")]
    TailscaleFailed(String),
    #[error("Riffra is not connected to a Host.")]
    HostNotConnected,
}

impl From<BrowserAccessFailure> for BrowserAccessMode {
    fn from(failure: BrowserAccessFailure) -> Self {
        Self::Failed {
            reason: failure.to_string(),
        }
    }
}

trait BrowserAccessOutlet: Send + Sync + 'static {
    fn emit_state(&self, state: &BrowserAccessState);
}

struct TauriBrowserAccessOutlet {
    app: AppHandle,
}

impl BrowserAccessOutlet for TauriBrowserAccessOutlet {
    fn emit_state(&self, state: &BrowserAccessState) {
        if let Err(error) = self.app.emit("browser-access-changed", state) {
            tracing::debug!(%error, "Browser access state event could not be delivered");
        }
        crate::window_lifecycle::sync_tray_tooltip(&self.app);
    }
}

/// A published browser access session; present exactly while the mode is `On`.
struct ActiveSession {
    device: TailscaleDevice,
    web: Arc<dyn RunningWeb>,
}

struct Inner {
    revision: u64,
    access: BrowserAccessMode,
    generation: u64,
    active: Option<ActiveSession>,
    shutting_down: bool,
}

impl Inner {
    fn snapshot(&self) -> BrowserAccessState {
        BrowserAccessState {
            revision: self.revision,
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
    outlet: Arc<dyn BrowserAccessOutlet>,
    tailscale: Arc<dyn TailscaleOperations>,
    gateway: Arc<dyn BrowserAccessGateway>,
    inner: Mutex<Inner>,
    changed: Condvar,
}

impl BrowserAccessManager {
    /// Creates the Desktop browser access manager.
    pub(crate) fn open(app: AppHandle, riffra_binary: PathBuf, web_root: PathBuf) -> Arc<Self> {
        Self::new(
            Arc::new(TauriBrowserAccessOutlet { app }),
            Arc::new(Tailscale),
            Arc::new(WebGateway::new(riffra_binary, web_root)),
        )
    }

    fn new(
        outlet: Arc<dyn BrowserAccessOutlet>,
        tailscale: Arc<dyn TailscaleOperations>,
        gateway: Arc<dyn BrowserAccessGateway>,
    ) -> Arc<Self> {
        Arc::new(Self {
            outlet,
            tailscale,
            gateway,
            inner: Mutex::new(Inner {
                revision: 0,
                access: BrowserAccessMode::Off,
                generation: 0,
                active: None,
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
        self.outlet.emit_state(&state);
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
            BrowserAccessMode::Off | BrowserAccessMode::Failed { .. } => None,
            BrowserAccessMode::Starting => Some("Browser access is already starting."),
            BrowserAccessMode::On { .. } => Some("Browser access is already on."),
            BrowserAccessMode::Stopping => Some("Browser access is stopping."),
        };
        if let Some(message) = rejection {
            return Err(NativeCommandError::invalid_request(message));
        }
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
        let web = match self.open_session(generation, instance_id, &device) {
            Ok(web) => web,
            Err(interruption) => return Ok(self.finish_interrupted(interruption, Some(&device))),
        };
        let on = BrowserAccessMode::On {
            url: device.url(),
            login: device.login.clone(),
        };
        let session = ActiveSession { device, web };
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
    ) -> Result<Arc<dyn RunningWeb>, StartInterruption> {
        self.ensure_running()?;
        let port = self.tailscale.port_8447(&device.hostname)?;
        if port == Port8447::InUse {
            return Err(BrowserAccessFailure::PortInUse.into());
        }
        self.ensure_running()?;
        let web = self.gateway.launch(&WebLaunch {
            instance_id,
            origin: device.url(),
            login: device.login.clone(),
        })?;
        self.watch(generation, Arc::clone(&web));
        if port == Port8447::Unused
            && let Err(interruption) = self.publish(device)
        {
            web.stop();
            return Err(interruption);
        }
        Ok(web)
    }

    fn publish(&self, device: &TailscaleDevice) -> Result<(), StartInterruption> {
        self.ensure_running()?;
        let published = self.tailscale.publish().and_then(|()| {
            match self.tailscale.port_8447(&device.hostname)? {
                Port8447::Riffra => Ok(()),
                Port8447::Unused => Err(BrowserAccessFailure::TailscaleFailed(format!(
                    "port {BROWSER_ACCESS_PORT} was not published"
                ))),
                Port8447::InUse => Err(BrowserAccessFailure::PortInUse),
            }
        });
        // A command that failed or timed out may still have published the port.
        if let Err(failure) = published {
            self.withdraw(device)?;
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
        ) {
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
        let withdrawn = self.withdraw(&session.device);
        session.web.stop();
        let access = match withdrawn {
            Ok(()) => closed,
            Err(failure) => failure.into(),
        };
        self.transition(self.lock(), access, Some(&session.device))
    }

    /// Removes the publication when port 8447 still holds Riffra's.
    fn withdraw(&self, device: &TailscaleDevice) -> Result<(), BrowserAccessFailure> {
        let withdrawn = self
            .tailscale
            .port_8447(&device.hostname)
            .and_then(|port| match port {
                Port8447::Riffra => self.tailscale.withdraw(),
                Port8447::Unused | Port8447::InUse => Ok(()),
            });
        withdrawn.map_err(|error| {
            tracing::warn!(
                reason = %device.redact(&error.to_string()),
                "Browser access publication could not be withdrawn"
            );
            BrowserAccessFailure::WithdrawFailed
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

    struct NoopOutlet;

    impl BrowserAccessOutlet for NoopOutlet {
        fn emit_state(&self, _state: &BrowserAccessState) {}
    }

    struct FakeTailscale {
        port: Mutex<Port8447>,
        publish_result: Result<(), BrowserAccessFailure>,
        publish_gate: Option<Arc<Gate>>,
    }

    fn fake_tailscale(
        port: Port8447,
        publish_result: Result<(), BrowserAccessFailure>,
        publish_gate: Option<Arc<Gate>>,
    ) -> Arc<FakeTailscale> {
        Arc::new(FakeTailscale {
            port: Mutex::new(port),
            publish_result,
            publish_gate,
        })
    }

    impl FakeTailscale {
        fn port(&self) -> Port8447 {
            *self.port.lock().expect("tailscale lock was poisoned")
        }
    }

    impl TailscaleOperations for FakeTailscale {
        fn device(&self) -> Result<TailscaleDevice, BrowserAccessFailure> {
            Ok(TailscaleDevice {
                hostname: TEST_HOSTNAME.into(),
                login: TEST_LOGIN.into(),
            })
        }

        fn port_8447(&self, _hostname: &str) -> Result<Port8447, BrowserAccessFailure> {
            Ok(self.port())
        }

        fn publish(&self) -> Result<(), BrowserAccessFailure> {
            if let Some(gate) = &self.publish_gate {
                gate.entered.wait();
                gate.release.wait();
            }
            *self.port.lock().expect("tailscale lock was poisoned") = Port8447::Riffra;
            self.publish_result.clone()
        }

        fn withdraw(&self) -> Result<(), BrowserAccessFailure> {
            *self.port.lock().expect("tailscale lock was poisoned") = Port8447::Unused;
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
    struct FakeGateway {
        launched: Mutex<Vec<Arc<FakeWeb>>>,
    }

    impl FakeGateway {
        fn web(&self, index: usize) -> Arc<FakeWeb> {
            Arc::clone(&self.launched.lock().expect("gateway lock was poisoned")[index])
        }
    }

    impl BrowserAccessGateway for FakeGateway {
        fn launch(&self, _launch: &WebLaunch) -> Result<Arc<dyn RunningWeb>, BrowserAccessFailure> {
            let web = Arc::new(FakeWeb::default());
            self.launched
                .lock()
                .expect("gateway lock was poisoned")
                .push(Arc::clone(&web));
            let running: Arc<dyn RunningWeb> = web;
            Ok(running)
        }
    }

    fn make_manager(
        tailscale: Arc<FakeTailscale>,
    ) -> (Arc<BrowserAccessManager>, Arc<FakeGateway>) {
        let gateway = Arc::new(FakeGateway::default());
        let manager = BrowserAccessManager::new(
            Arc::new(NoopOutlet),
            tailscale,
            Arc::clone(&gateway) as Arc<dyn BrowserAccessGateway>,
        );
        (manager, gateway)
    }

    #[test]
    fn publish_failure_stops_web_and_reports_failed() {
        // Arrange
        let tailscale = fake_tailscale(
            Port8447::Unused,
            Err(BrowserAccessFailure::PublishTimedOut),
            None,
        );
        let (manager, gateway) = make_manager(Arc::clone(&tailscale));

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
        assert!(gateway.web(0).stopped());
        assert_eq!(tailscale.port(), Port8447::Unused);
    }

    #[test]
    fn an_old_generation_exit_does_not_change_a_restarted_session() {
        // Arrange
        let tailscale = fake_tailscale(Port8447::Unused, Ok(()), None);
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
        assert_eq!(tailscale.port(), Port8447::Riffra);
        manager.stop().unwrap();
    }

    #[test]
    fn shutdown_during_start_leaves_no_process_or_publication() {
        // Arrange
        let gate = gate();
        let tailscale = fake_tailscale(Port8447::Unused, Ok(()), Some(Arc::clone(&gate)));
        let (manager, gateway) = make_manager(Arc::clone(&tailscale));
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
        assert!(gateway.web(0).stopped());
        assert_eq!(tailscale.port(), Port8447::Unused);
    }
}
