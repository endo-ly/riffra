//! Desktop-side ownership and routing for the currently connected Host.

use crate::host_process::detached_host_command;
#[cfg(windows)]
use crate::host_process::process_executable;
use crate::model::BootstrapState;
use riffra_api::output::HostBootstrap;
use riffra_api::params::EmptyParams;
use riffra_api::{CommandDecodeError, CommandScope, ControlCommand, ControlOutput, RuntimeCommand};
use riffra_control::{
    ControlResponse, HostEventFrame, LocalHostClient, LocalHostEventStreamHandle,
    LocalHostRegistry, ProtocolError, RequestOrigin,
};
use riffra_core::new_instance_id;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, RwLock, RwLockWriteGuard};
use std::thread;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter};
use ts_rs::TS;

const EVENT_BUFFER_LIMIT: usize = 512;
const SHUTDOWN_BARRIER_TIMEOUT: Duration = Duration::from_secs(10);
const HOST_STARTUP_TIMEOUT: Duration = Duration::from_secs(30);
const HOST_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(15);

/// The kind of Host currently used by the Desktop shell.
#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq, TS)]
#[serde(rename_all = "lowercase")]
pub enum HostConnectionMode {
    Attached,
    Disconnected,
}

/// A serializable snapshot of the current Host connection.
#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq, TS)]
#[serde(rename_all = "camelCase")]
pub struct HostConnectionState {
    pub mode: HostConnectionMode,
    pub generation: u64,
    pub data_root: Option<String>,
    pub instance_id: Option<String>,
    pub pid: Option<u32>,
    pub reason: Option<String>,
}

/// Structured error exposed by the Desktop command boundary.
#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq, TS)]
#[serde(rename_all = "camelCase")]
pub struct NativeCommandError {
    pub code: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "unknown")]
    pub details: Option<Value>,
}

impl NativeCommandError {
    pub(crate) fn host_unavailable(message: impl Into<String>) -> Self {
        Self {
            code: "hostUnavailable".into(),
            message: message.into(),
            details: None,
        }
    }

    pub(crate) fn invalid_request(message: impl Into<String>) -> Self {
        Self {
            code: "invalidRequest".into(),
            message: message.into(),
            details: None,
        }
    }

    pub(crate) fn command_failed(message: impl Into<String>) -> Self {
        Self {
            code: "commandFailed".into(),
            message: message.into(),
            details: None,
        }
    }
}

impl From<CommandDecodeError> for NativeCommandError {
    fn from(error: CommandDecodeError) -> Self {
        let message = error.to_string();
        Self {
            code: "invalidRequest".into(),
            message,
            details: Some(error.details()),
        }
    }
}

impl From<ProtocolError> for NativeCommandError {
    fn from(error: ProtocolError) -> Self {
        Self {
            code: error.code.to_string(),
            message: error.message,
            details: error.details,
        }
    }
}

impl std::fmt::Display for NativeCommandError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for NativeCommandError {}

impl From<NativeCommandError> for String {
    fn from(error: NativeCommandError) -> Self {
        error.to_string()
    }
}

/// The new Host state and bootstrap returned after a successful reconnect.
#[derive(Clone, Debug, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct HostConnectionBootstrap {
    pub state: HostConnectionState,
    pub bootstrap: BootstrapState,
}

/// The Host connection state sent to the WebView when a connection changes or is invalidated.
#[derive(Clone, Debug, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct HostConnectionChangedEvent {
    pub state: HostConnectionState,
    pub bootstrap: Option<BootstrapState>,
}

enum ActiveHost {
    Attached {
        client: Arc<LocalHostClient>,
        data_root: PathBuf,
        instance_id: String,
        pid: u32,
        generation: u64,
        events: AttachedEventStream,
    },
    Disconnected {
        data_root: Option<PathBuf>,
        instance_id: Option<String>,
        pid: Option<u32>,
        generation: u64,
        reason: String,
    },
}

/// The Desktop-side half of one attached Host event connection.
struct AttachedEventStream {
    stop: Arc<AtomicBool>,
    closer: LocalHostEventStreamHandle,
    reader: Mutex<Option<thread::JoinHandle<()>>>,
}

impl AttachedEventStream {
    /// Closes the connection and stops a blocked reader promptly.
    ///
    /// Windows pipe reads here are synchronous, so closing the stream alone
    /// cannot wake the reader; its pending read is cancelled on its own
    /// thread. The bounded retries close the window where a reader re-enters
    /// its blocking read after one cancellation.
    fn halt(&self) {
        self.stop.store(true, Ordering::Release);
        let handle = self.reader.lock().ok().and_then(|mut reader| reader.take());
        let Some(handle) = handle else {
            return;
        };
        for _ in 0..100 {
            self.closer.close();
            #[cfg(windows)]
            riffra_control::transport::cancel_synchronous_io(&handle);
            if handle.is_finished() {
                let _ = handle.join();
                return;
            }
            thread::sleep(Duration::from_millis(20));
        }
        // A reader stuck in a driver read cannot be joined without blocking the
        // caller; detach it so the bounded shutdown path returns.
        drop(handle);
    }
}

impl ActiveHost {
    fn state(&self) -> HostConnectionState {
        match self {
            Self::Attached {
                data_root,
                instance_id,
                pid,
                generation,
                ..
            } => HostConnectionState {
                mode: HostConnectionMode::Attached,
                generation: *generation,
                data_root: Some(data_root.to_string_lossy().into_owned()),
                instance_id: Some(instance_id.clone()),
                pid: Some(*pid),
                reason: None,
            },
            Self::Disconnected {
                data_root,
                instance_id,
                pid,
                generation,
                reason,
            } => HostConnectionState {
                mode: HostConnectionMode::Disconnected,
                generation: *generation,
                data_root: data_root
                    .as_ref()
                    .map(|root| root.to_string_lossy().into_owned()),
                instance_id: instance_id.clone(),
                pid: *pid,
                reason: Some(reason.clone()),
            },
        }
    }
}

struct OwnedHost {
    child: std::process::Child,
}

impl OwnedHost {
    fn pid(&self) -> u32 {
        self.child.id()
    }

    fn is_alive(&mut self) -> Result<bool, String> {
        match self.child.try_wait() {
            Ok(None) => Ok(true),
            Ok(Some(_)) => Ok(false),
            Err(error) => Err(format!(
                "managed Host process status could not be read: {error}"
            )),
        }
    }
}

struct PreparedHost {
    active: ActiveHost,
    bootstrap: HostBootstrap,
    reader_error: Option<Arc<Mutex<Option<String>>>>,
}

#[derive(Debug)]
enum BootstrapRequestError {
    Connection(String),
    Response(String),
}

impl std::fmt::Display for BootstrapRequestError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Connection(error) => write!(formatter, "Host connection failed: {error}"),
            Self::Response(error) => formatter.write_str(error),
        }
    }
}

enum ConnectionMessage {
    Event {
        generation: u64,
        frame: HostEventFrame,
    },
    Disconnected {
        generation: u64,
        reason: String,
    },
}

struct ConnectionOperationGuard<'a> {
    flag: &'a AtomicBool,
}

impl Drop for ConnectionOperationGuard<'_> {
    fn drop(&mut self) {
        self.flag.store(false, Ordering::Release);
    }
}

/// Boundary that delivers generation-aware connection events to the shell,
/// kept abstract so the connection logic is testable without a Tauri app.
trait ConnectionEventOutlet: Send + Sync + 'static {
    fn emit_host_event(&self, event: &str, payload: Value);
    fn emit_connection_changed(&self, connection: &HostConnectionBootstrap);
    fn emit_invalidated(&self, state: &HostConnectionState, bootstrap: Option<&BootstrapState>);
}

/// Delivers Host events to the WebView through Tauri.
struct TauriConnectionOutlet {
    app: AppHandle,
}

impl ConnectionEventOutlet for TauriConnectionOutlet {
    fn emit_host_event(&self, event: &str, payload: Value) {
        if let Err(error) = self.app.emit(event, payload) {
            tracing::debug!(error = %error, "Desktop Host event could not be delivered");
        }
    }

    fn emit_connection_changed(&self, connection: &HostConnectionBootstrap) {
        if let Err(error) = self.app.emit("host-connection-changed", connection) {
            tracing::debug!(error = %error, "Desktop Host connection event could not be delivered");
        }
    }

    fn emit_invalidated(&self, state: &HostConnectionState, bootstrap: Option<&BootstrapState>) {
        if let Err(error) = self.app.emit(
            "host-connection-changed",
            HostConnectionChangedEvent {
                state: state.clone(),
                bootstrap: bootstrap.cloned(),
            },
        ) {
            tracing::debug!(error = %error, "Desktop Host invalidation event could not be delivered");
        }
    }
}

/// Converts Host events from the attached event stream into generation-aware shell events.
struct DesktopEventRouter {
    outlet: Arc<dyn ConnectionEventOutlet>,
    active_generation: AtomicU64,
    discarded_through: AtomicU64,
    delivery: Mutex<()>,
    pending: Mutex<BTreeMap<u64, Vec<HostEventFrame>>>,
    active_project_id: RwLock<Option<String>>,
}

impl DesktopEventRouter {
    fn new(outlet: Arc<dyn ConnectionEventOutlet>) -> Arc<Self> {
        Arc::new(Self {
            outlet,
            active_generation: AtomicU64::new(0),
            discarded_through: AtomicU64::new(0),
            delivery: Mutex::new(()),
            pending: Mutex::new(BTreeMap::new()),
            active_project_id: RwLock::new(None),
        })
    }

    fn receive(&self, generation: u64, frame: HostEventFrame) {
        if matches!(
            frame.event.as_str(),
            "plugin-state-changed"
                | "plugin-parameter-changed"
                | "rig-plugin-state-changed"
                | "rig-plugin-state-final"
        ) {
            return;
        }
        let _delivery = self
            .delivery
            .lock()
            .expect("Host event delivery lock was poisoned");
        let active_generation = self.active_generation.load(Ordering::Acquire);
        if generation != active_generation
            && generation <= self.discarded_through.load(Ordering::Acquire)
        {
            return;
        }
        match generation.cmp(&active_generation) {
            std::cmp::Ordering::Equal => self.emit_frame(frame),
            std::cmp::Ordering::Greater => {
                let mut pending = self.pending.lock().expect("Host event buffer was poisoned");
                let queue = pending.entry(generation).or_default();
                if queue.len() < EVENT_BUFFER_LIMIT || !is_telemetry_event(&frame.event) {
                    queue.push(frame);
                } else if let Some(previous) = queue
                    .iter_mut()
                    .rev()
                    .find(|previous| previous.event == frame.event)
                {
                    *previous = frame;
                }
            }
            std::cmp::Ordering::Less => {}
        }
    }

    fn discard(&self, generation: u64) {
        let _delivery = self
            .delivery
            .lock()
            .expect("Host event delivery lock was poisoned");
        self.discarded_through
            .fetch_max(generation, Ordering::AcqRel);
        self.pending
            .lock()
            .expect("Host event buffer was poisoned")
            .remove(&generation);
    }

    fn activate(&self, generation: u64, connection: &HostConnectionBootstrap) {
        let _delivery = self
            .delivery
            .lock()
            .expect("Host event delivery lock was poisoned");
        self.active_generation.store(generation, Ordering::Release);
        self.pending
            .lock()
            .expect("Host event buffer was poisoned")
            .retain(|queued_generation, _| *queued_generation >= generation);
        self.set_active_project(&connection.bootstrap.project_state.active_project_id);
        self.outlet.emit_connection_changed(connection);
        let queued = self
            .pending
            .lock()
            .expect("Host event buffer was poisoned")
            .remove(&generation)
            .unwrap_or_default();
        for frame in queued {
            self.emit_frame(frame);
        }
    }

    fn invalidate(
        &self,
        generation: u64,
        connection: &HostConnectionState,
        bootstrap: Option<&BootstrapState>,
    ) {
        let _delivery = self
            .delivery
            .lock()
            .expect("Host event delivery lock was poisoned");
        self.active_generation.store(generation, Ordering::Release);
        self.pending
            .lock()
            .expect("Host event buffer was poisoned")
            .retain(|queued_generation, _| *queued_generation >= generation);
        self.outlet.emit_invalidated(connection, bootstrap);
    }

    /// Delivers a frame of the active generation to the WebView, keeping the
    /// Project bound to Desktop commands aligned with what the WebView shows.
    fn emit_frame(&self, frame: HostEventFrame) {
        if frame.event == "project-activated"
            && let Some(project_id) = frame.payload["projectState"]["activeProjectId"].as_str()
        {
            self.set_active_project(project_id);
        }
        self.outlet
            .emit_host_event(&frame.event.clone(), frame.payload);
    }

    fn set_active_project(&self, project_id: &str) {
        *self
            .active_project_id
            .write()
            .expect("active Project lock was poisoned") = Some(project_id.to_owned());
    }

    fn active_project(&self) -> Option<String> {
        self.active_project_id
            .read()
            .expect("active Project lock was poisoned")
            .clone()
    }
}

/// Configuration for connecting to or starting the Desktop's Host.
#[derive(Clone)]
pub struct DesktopHostSettings {
    pub data_root: PathBuf,
    pub built_in_instruments_root: PathBuf,
    pub showcase_resources_root: PathBuf,
    pub safe_mode: bool,
    pub riffra_binary: PathBuf,
    pub engine_binary: PathBuf,
}

/// Coordinates the Attached and Disconnected Host lifecycle.
pub struct HostConnectionManager {
    active: RwLock<ActiveHost>,
    bootstrap: RwLock<Option<HostBootstrap>>,
    operation_barrier: RwLock<()>,
    connecting: AtomicBool,
    owned_host: Mutex<Option<OwnedHost>>,
    next_generation: AtomicU64,
    settings: DesktopHostSettings,
    registry: LocalHostRegistry,
    router: Arc<DesktopEventRouter>,
    messages: Sender<ConnectionMessage>,
}

impl HostConnectionManager {
    /// Creates the manager and connects to or starts the Desktop's Host.
    pub fn open(app: AppHandle, settings: DesktopHostSettings) -> Result<Arc<Self>, String> {
        Self::start(
            Arc::new(TauriConnectionOutlet { app }),
            settings,
            LocalHostRegistry::current_user(),
        )
    }

    fn start(
        outlet: Arc<dyn ConnectionEventOutlet>,
        settings: DesktopHostSettings,
        registry: LocalHostRegistry,
    ) -> Result<Arc<Self>, String> {
        let router = DesktopEventRouter::new(outlet);
        let (messages, receiver) = mpsc::channel();
        let manager = Arc::new(Self {
            active: RwLock::new(ActiveHost::Disconnected {
                data_root: Some(settings.data_root.clone()),
                instance_id: None,
                pid: None,
                generation: 0,
                reason: "Host is starting".into(),
            }),
            bootstrap: RwLock::new(None),
            operation_barrier: RwLock::new(()),
            connecting: AtomicBool::new(false),
            owned_host: Mutex::new(None),
            next_generation: AtomicU64::new(1),
            settings,
            registry,
            router,
            messages,
        });
        manager.start_message_loop(receiver)?;
        manager.initialize()
    }

    fn initialize(self: &Arc<Self>) -> Result<Arc<Self>, String> {
        let prepared = match self.prepare_connection(1) {
            Ok(prepared) => prepared,
            Err(error) => {
                self.router.discard(1);
                return Err(error);
            }
        };
        let (_, old) = self.install_prepared(prepared)?;
        self.retire_old(old, None);
        Ok(Arc::clone(self))
    }

    fn start_message_loop(
        self: &Arc<Self>,
        receiver: Receiver<ConnectionMessage>,
    ) -> Result<(), String> {
        let weak = Arc::downgrade(self);
        thread::Builder::new()
            .name("riffra-desktop-host-events".into())
            .spawn(move || {
                while let Ok(message) = receiver.recv() {
                    let Some(manager) = weak.upgrade() else {
                        break;
                    };
                    manager.handle_message(message);
                }
            })
            .map(|_| ())
            .map_err(|error| {
                tracing::error!(%error, "Desktop Host event loop thread could not start");
                format!("Desktop Host event loop thread could not start: {error}")
            })
    }

    fn handle_message(&self, message: ConnectionMessage) {
        match message {
            ConnectionMessage::Event { generation, frame } => {
                self.router.receive(generation, frame);
            }
            ConnectionMessage::Disconnected { generation, reason } => {
                self.handle_disconnect(generation, reason);
            }
        }
    }

    fn handle_disconnect(&self, generation: u64, reason: String) {
        let Ok(_write) = self.operation_barrier.write() else {
            return;
        };
        let previous = {
            let Ok(mut active) = self.active.write() else {
                return;
            };
            let should_disconnect = matches!(
                &*active,
                ActiveHost::Attached {
                    generation: active_generation,
                    ..
                } if *active_generation == generation
            );
            if !should_disconnect {
                return;
            }
            let state = active.state();
            let disconnected_generation = self.allocate_generation();
            std::mem::replace(
                &mut *active,
                ActiveHost::Disconnected {
                    data_root: state.data_root.map(PathBuf::from),
                    instance_id: state.instance_id,
                    pid: state.pid,
                    generation: disconnected_generation,
                    reason,
                },
            )
        };
        let state = {
            let Ok(active) = self.active.read() else {
                return;
            };
            active.state()
        };
        drop(_write);
        if let ActiveHost::Attached { events, .. } = previous {
            events.halt();
        }
        let bootstrap = self.bootstrap.read().ok().and_then(|b| b.clone());
        let bootstrap = bootstrap.map(|bootstrap| self.to_desktop_bootstrap(&state, &bootstrap));
        self.router
            .invalidate(state.generation, &state, bootstrap.as_ref());
    }

    fn install_prepared(
        &self,
        mut prepared: PreparedHost,
    ) -> Result<(HostConnectionBootstrap, ActiveHost), String> {
        let state = prepared.active.state();
        let generation = state.generation;
        let reader_error = prepared.reader_error.as_ref().and_then(|status| {
            status
                .lock()
                .expect("Host event reader status was poisoned")
                .clone()
        });
        if let Some(error) = reader_error {
            self.router.discard(generation);
            self.retire_old(prepared.active, None);
            return Err(format!("Host event connection failed: {error}"));
        }
        let result = (|| {
            let mut active = self
                .active
                .write()
                .map_err(|_| "Host connection lock was poisoned".to_string())?;
            let mut bootstrap = self
                .bootstrap
                .write()
                .map_err(|_| "Host bootstrap lock was poisoned".to_string())?;
            let connection = HostConnectionBootstrap {
                bootstrap: self.to_desktop_bootstrap(&state, &prepared.bootstrap),
                state,
            };
            std::mem::swap(&mut *active, &mut prepared.active);
            *bootstrap = Some(prepared.bootstrap.clone());
            drop(bootstrap);
            drop(active);
            self.router.activate(generation, &connection);
            Ok(connection)
        })();
        match result {
            Ok(connection) => Ok((connection, prepared.active)),
            Err(error) => {
                self.router.discard(generation);
                self.retire_old(prepared.active, None);
                Err(error)
            }
        }
    }

    fn begin_connection_operation(&self) -> Result<ConnectionOperationGuard<'_>, String> {
        if self.connecting.swap(true, Ordering::AcqRel) {
            return Err("A Host connection is already in progress".into());
        }
        Ok(ConnectionOperationGuard {
            flag: &self.connecting,
        })
    }

    fn prepare_connection(&self, generation: u64) -> Result<PreparedHost, String> {
        if let Some(client) = self.find_running_host()? {
            return self.prepare_attached(client, generation);
        }
        if self.owned_host_pid()?.is_some() {
            return Err(
                "Desktop-managed Riffra Host is running but its control endpoint is unavailable"
                    .into(),
            );
        }
        let owned = self.spawn_managed_host()?;
        let pid = owned.pid();
        *self
            .owned_host
            .lock()
            .expect("owned Host lock was poisoned") = Some(owned);
        let deadline = Instant::now() + HOST_STARTUP_TIMEOUT;
        let mut last_error = None;
        loop {
            match self.find_running_host() {
                Ok(Some(client)) => {
                    let managed = client.descriptor().pid == pid;
                    return match self.prepare_attached(client, generation) {
                        Ok(prepared) => Ok(prepared),
                        Err(error) => {
                            if managed {
                                let owned = self.take_owned_host_matching(pid);
                                self.stop_owned_host(None, owned);
                            }
                            Err(error)
                        }
                    };
                }
                Ok(None) => {}
                Err(error) => last_error = Some(error),
            }
            match self.owned_host_matches(pid) {
                Ok(true) => {}
                Ok(false) => {
                    return Err(match last_error {
                        Some(error) => {
                            format!("Riffra Host exited before it became attachable: {error}")
                        }
                        None => "Riffra Host exited before publishing its control endpoint".into(),
                    });
                }
                Err(error) => {
                    let owned = self.take_owned_host_matching(pid);
                    self.stop_owned_host(None, owned);
                    return Err(error);
                }
            }
            if Instant::now() >= deadline {
                let detail = last_error
                    .map(|error| format!(": {error}"))
                    .unwrap_or_default();
                let owned = self.take_owned_host_matching(pid);
                self.stop_owned_host(None, owned);
                return Err(format!(
                    "Riffra Host did not publish its control endpoint within {} seconds{detail}",
                    HOST_STARTUP_TIMEOUT.as_secs()
                ));
            }
            thread::sleep(Duration::from_millis(50));
        }
    }

    fn find_running_host(&self) -> Result<Option<LocalHostClient>, String> {
        match LocalHostClient::connect_data_root(&self.settings.data_root) {
            Ok(client) => match request_host_status(&client) {
                Ok(_) => return Ok(Some(client)),
                Err(error) => {
                    tracing::debug!(%error, "Published Host endpoint did not answer host.status");
                }
            },
            Err(error) => {
                tracing::debug!(%error, "Published Host endpoint could not be reached");
            }
        }
        let discovered = self
            .registry
            .discover(|registration| {
                ControlCommand::from(RuntimeCommand::HostStatus(EmptyParams::default()))
                    .into_request(
                        format!("desktop-discovery-{}", registration.instance_id),
                        RequestOrigin::Person,
                    )
            })
            .map_err(|error| format!("Local Host discovery failed: {error}"))?;
        Ok(discovered
            .into_iter()
            .find(|host| host.registration.data_root == self.settings.data_root)
            .map(|host| host.client))
    }

    fn spawn_managed_host(&self) -> Result<OwnedHost, String> {
        let mut command = detached_host_command(&self.settings.riffra_binary);
        command
            .arg("--data-root")
            .arg(&self.settings.data_root)
            .arg("serve")
            .arg("--managed-by-client-pid")
            .arg(std::process::id().to_string())
            .env(
                "RIFFRA_BUILTIN_INSTRUMENTS_ROOT",
                &self.settings.built_in_instruments_root,
            )
            .env(
                "RIFFRA_SHOWCASE_RESOURCES_ROOT",
                &self.settings.showcase_resources_root,
            )
            .env("RIFFRA_ENGINE_BINARY", &self.settings.engine_binary);
        if self.settings.safe_mode {
            command.arg("--safe-mode");
        }
        let child = command.spawn().map_err(|error| {
            format!(
                "Riffra Host could not be started from {}: {error}",
                self.settings.riffra_binary.display()
            )
        })?;
        Ok(OwnedHost { child })
    }

    fn prepare_attached(
        &self,
        client: LocalHostClient,
        generation: u64,
    ) -> Result<PreparedHost, String> {
        let data_root = self.settings.data_root.clone();
        let client = Arc::new(client);
        let descriptor = client.descriptor().clone();
        let mut event_stream = client
            .open_event_stream()
            .map_err(|error| error.to_string())?;
        let closer = event_stream
            .close_handle()
            .map_err(|error| error.to_string())?;
        let stop = Arc::new(AtomicBool::new(false));
        let reader_stop = Arc::clone(&stop);
        let reader_error = Arc::new(Mutex::new(None));
        let reader_failure = Arc::clone(&reader_error);
        let messages = self.messages.clone();
        let reader = thread::Builder::new()
            .name(format!("riffra-host-events-{generation}"))
            .spawn(move || {
                loop {
                    match event_stream.recv() {
                        Ok(frame) if !reader_stop.load(Ordering::Acquire) => {
                            if messages
                                .send(ConnectionMessage::Event { generation, frame })
                                .is_err()
                            {
                                break;
                            }
                        }
                        Ok(_) => break,
                        Err(error) => {
                            if !reader_stop.load(Ordering::Acquire) {
                                let reason = error.to_string();
                                if let Ok(mut failure) = reader_failure.lock() {
                                    *failure = Some(reason.clone());
                                }
                                let _ = messages
                                    .send(ConnectionMessage::Disconnected { generation, reason });
                            }
                            break;
                        }
                    }
                }
            });
        let reader = match reader {
            Ok(reader) => reader,
            // A failed spawn drops the reader closure and its stream, which
            // closes the event connection.
            Err(error) => return Err(format!("Host event reader could not start: {error}")),
        };
        let events = AttachedEventStream {
            stop,
            closer,
            reader: Mutex::new(Some(reader)),
        };
        let bootstrap = match self.request_bootstrap(&client) {
            Ok(bootstrap) => bootstrap,
            Err(error) => {
                events.halt();
                return Err(error.to_string());
            }
        };
        if let Some(error) = reader_error
            .lock()
            .expect("Host event reader status was poisoned")
            .clone()
        {
            events.halt();
            return Err(format!("Host event connection failed: {error}"));
        }
        Ok(PreparedHost {
            active: ActiveHost::Attached {
                client,
                data_root,
                instance_id: descriptor.instance_id,
                pid: descriptor.pid,
                generation,
                events,
            },
            bootstrap,
            reader_error: Some(reader_error),
        })
    }

    fn request_bootstrap(
        &self,
        client: &LocalHostClient,
    ) -> Result<HostBootstrap, BootstrapRequestError> {
        let response = client
            .request(
                &ControlCommand::from(RuntimeCommand::HostBootstrap(EmptyParams {})).into_request(
                    format!("desktop-bootstrap-{}", new_instance_id()),
                    RequestOrigin::Person,
                ),
            )
            .map_err(|error| BootstrapRequestError::Connection(error.to_string()))?;
        match response_output(response) {
            Ok(ControlOutput::HostBootstrap(bootstrap)) => Ok(*bootstrap),
            Ok(output) => Err(BootstrapRequestError::Response(
                unexpected_output(output).to_string(),
            )),
            Err(error) => Err(BootstrapRequestError::Response(error.to_string())),
        }
    }

    /// Returns the current connection snapshot.
    pub fn state(&self) -> HostConnectionState {
        let _read = self
            .operation_barrier
            .read()
            .expect("Host operation barrier was poisoned");
        self.active_state()
    }

    fn active_state(&self) -> HostConnectionState {
        self.active
            .read()
            .expect("Host connection lock was poisoned")
            .state()
    }

    /// Reconnects to the running Host or starts one when none is running.
    pub fn reconnect(&self) -> Result<HostConnectionBootstrap, String> {
        let _operation = self.begin_connection_operation()?;
        let generation = self.allocate_generation();
        let prepared = match self.prepare_connection(generation) {
            Ok(prepared) => prepared,
            Err(error) => {
                self.router.discard(generation);
                return Err(error);
            }
        };
        let new_pid = prepared.active.state().pid;
        let write = match self.operation_barrier.write() {
            Ok(write) => write,
            Err(_) => {
                self.router.discard(generation);
                self.retire_old(prepared.active, None);
                return Err("Host operation barrier was poisoned".into());
            }
        };
        let installed = self.install_prepared(prepared);
        drop(write);
        let (connection, old) = installed?;
        self.retire_old(old, new_pid);
        Ok(connection)
    }

    /// Runs one Control Command through the current Host.
    ///
    /// A Project-scoped command is bound to the active Project known to this
    /// Desktop, which follows every Project activation result.
    pub fn dispatch(&self, command: ControlCommand) -> Result<ControlOutput, NativeCommandError> {
        let _read = self.operation_barrier.read().map_err(|_| {
            NativeCommandError::command_failed("Host operation barrier was poisoned")
        })?;
        let scope = command.policy().scope;
        let expected_project_id = if scope == CommandScope::Host {
            None
        } else {
            Some(self.router.active_project().ok_or_else(|| {
                NativeCommandError::invalid_request("active Project is not available")
            })?)
        };
        let (client, generation) = {
            let active = self.active.read().map_err(|_| {
                NativeCommandError::command_failed("Host connection lock was poisoned")
            })?;
            match &*active {
                ActiveHost::Attached {
                    client, generation, ..
                } => (Arc::clone(client), *generation),
                ActiveHost::Disconnected { reason, .. } => {
                    return Err(NativeCommandError::host_unavailable(format!(
                        "Host is disconnected: {reason}"
                    )));
                }
            }
        };
        let mut request = command.into_request(
            format!("desktop-command-{}", new_instance_id()),
            RequestOrigin::Person,
        );
        request.expected_project_id = expected_project_id;
        let (output, connection_failed) = match client.request(&request) {
            Ok(response) => (response_output(response), false),
            Err(error) => (
                Err(NativeCommandError::host_unavailable(error.to_string())),
                true,
            ),
        };
        let output = match output {
            Ok(output) => output,
            Err(error) => {
                if connection_failed
                    && self
                        .messages
                        .send(ConnectionMessage::Disconnected {
                            generation,
                            reason: error.message.clone(),
                        })
                        .is_err()
                {
                    tracing::warn!("Desktop Host event loop is unavailable");
                }
                return Err(error);
            }
        };
        if let ControlOutput::ProjectActivation(activation) = &output {
            self.router
                .set_active_project(&activation.project_state.active_project_id);
        }
        Ok(output)
    }

    /// Shuts down the Host owned by this Desktop process.
    ///
    /// External Hosts are only disconnected. The wait for in-flight commands
    /// and the managed Host process is bounded.
    pub fn shutdown(&self) {
        let barrier = acquire_shutdown_barrier(&self.operation_barrier);
        let previous = if barrier.is_some() {
            let Ok(mut active) = self.active.write() else {
                return;
            };
            let state = active.state();
            Some(std::mem::replace(
                &mut *active,
                ActiveHost::Disconnected {
                    data_root: state.data_root.map(PathBuf::from),
                    instance_id: state.instance_id,
                    pid: state.pid,
                    generation: state.generation,
                    reason: "Desktop is shutting down".into(),
                },
            ))
        } else {
            tracing::warn!("Desktop shutdown continued while a Host command was still running");
            None
        };
        drop(barrier);
        let owned = self.take_owned_host();
        match previous {
            Some(ActiveHost::Attached {
                client,
                pid,
                events,
                ..
            }) => {
                if owned.as_ref().is_some_and(|owned| owned.pid() == pid) {
                    self.stop_owned_host(Some(&client), owned);
                } else {
                    self.stop_owned_host(None, owned);
                }
                events.halt();
            }
            Some(ActiveHost::Disconnected { .. }) | None => {
                self.stop_owned_host(None, owned);
            }
        }
    }

    fn stop_owned_host(&self, client: Option<&LocalHostClient>, owned: Option<OwnedHost>) {
        let Some(mut owned) = owned else {
            return;
        };
        let pid = owned.pid();
        match owned.is_alive() {
            Ok(true) => {}
            Ok(false) => return,
            Err(error) => {
                tracing::warn!(pid, %error, "Managed Host process status could not be read");
                force_stop_owned_host(&mut owned, pid);
                return;
            }
        }
        let connected_client = match client {
            Some(_) => None,
            None => connect_owned_host_endpoint(&self.settings.data_root, pid),
        };
        let shutdown_requested = match client.or(connected_client.as_ref()) {
            Some(client) => match send_host_shutdown(client) {
                Ok(()) => true,
                Err(error) => {
                    tracing::warn!(pid, %error, "Managed Host shutdown request failed");
                    false
                }
            },
            None => false,
        };
        if !shutdown_requested {
            force_stop_owned_host(&mut owned, pid);
            return;
        }
        let deadline = Instant::now() + HOST_SHUTDOWN_TIMEOUT;
        loop {
            match owned.child.try_wait() {
                Ok(Some(_)) => return,
                Ok(None) => {
                    if Instant::now() >= deadline {
                        tracing::warn!(
                            pid,
                            timeout_seconds = HOST_SHUTDOWN_TIMEOUT.as_secs(),
                            "Managed Host did not exit after shutdown; terminating it"
                        );
                        force_stop_owned_host(&mut owned, pid);
                        return;
                    }
                    thread::sleep(Duration::from_millis(50));
                }
                Err(error) => {
                    tracing::warn!(pid, %error, "Managed Host process could not be waited for");
                    force_stop_owned_host(&mut owned, pid);
                    return;
                }
            }
        }
    }

    /// Rejects an update while an external Host runs from the installation
    /// directory, because the installer must replace those binaries on Windows.
    pub(crate) fn ensure_update_shutdown_safe(&self) -> Result<(), String> {
        #[cfg(not(windows))]
        {
            Ok(())
        }
        #[cfg(windows)]
        {
            let current_executable = std::env::current_exe().map_err(|error| {
                format!("Riffra executable path could not be resolved: {error}")
            })?;
            let install_directory = current_executable
                .parent()
                .ok_or_else(|| "Riffra executable has no parent directory".to_string())?;
            let managed_pid = self.owned_host_pid()?;
            reject_external_install_hosts(&self.registry, managed_pid, install_directory)
        }
    }

    pub(crate) fn desktop_bootstrap(&self) -> Result<BootstrapState, String> {
        let _read = self
            .operation_barrier
            .read()
            .map_err(|_| "Host operation barrier was poisoned".to_string())?;
        let state = self.active_state();
        let bootstrap = self.current_bootstrap()?;
        *self
            .bootstrap
            .write()
            .map_err(|_| "Host bootstrap lock was poisoned".to_string())? = Some(bootstrap.clone());
        Ok(self.to_desktop_bootstrap(&state, &bootstrap))
    }

    fn current_bootstrap(&self) -> Result<HostBootstrap, String> {
        let attached = {
            let active = self
                .active
                .read()
                .map_err(|_| "Host connection lock was poisoned".to_string())?;
            match &*active {
                ActiveHost::Attached {
                    client, generation, ..
                } => Some((Arc::clone(client), *generation)),
                ActiveHost::Disconnected { .. } => None,
            }
        };
        if let Some((client, generation)) = attached {
            return match self.request_bootstrap(&client) {
                Ok(bootstrap) => Ok(bootstrap),
                Err(BootstrapRequestError::Connection(error)) => {
                    if self
                        .messages
                        .send(ConnectionMessage::Disconnected {
                            generation,
                            reason: error.clone(),
                        })
                        .is_err()
                    {
                        tracing::warn!("Desktop Host event loop is unavailable");
                    }
                    Err(error)
                }
                Err(error) => Err(error.to_string()),
            };
        }
        self.bootstrap
            .read()
            .map_err(|_| "Host bootstrap lock was poisoned".to_string())?
            .clone()
            .ok_or_else(|| "Host is disconnected and has no bootstrap".to_string())
    }

    fn allocate_generation(&self) -> u64 {
        self.next_generation
            .fetch_add(1, Ordering::AcqRel)
            .saturating_add(1)
    }

    fn owned_host_pid(&self) -> Result<Option<u32>, String> {
        let mut owned = self
            .owned_host
            .lock()
            .expect("owned Host lock was poisoned");
        let Some(host) = owned.as_mut() else {
            return Ok(None);
        };
        let pid = host.pid();
        if host.is_alive()? {
            Ok(Some(pid))
        } else {
            *owned = None;
            Ok(None)
        }
    }

    fn owned_host_matches(&self, pid: u32) -> Result<bool, String> {
        let mut owned = self
            .owned_host
            .lock()
            .expect("owned Host lock was poisoned");
        let Some(host) = owned.as_mut() else {
            return Ok(false);
        };
        if host.pid() != pid {
            return Ok(false);
        }
        if host.is_alive()? {
            Ok(true)
        } else {
            *owned = None;
            Ok(false)
        }
    }

    fn take_owned_host(&self) -> Option<OwnedHost> {
        self.owned_host
            .lock()
            .expect("owned Host lock was poisoned")
            .take()
    }

    fn take_owned_host_matching(&self, pid: u32) -> Option<OwnedHost> {
        let mut owned = self
            .owned_host
            .lock()
            .expect("owned Host lock was poisoned");
        if owned.as_ref().is_some_and(|host| host.pid() == pid) {
            owned.take()
        } else {
            None
        }
    }

    fn retire_old(&self, old: ActiveHost, new_pid: Option<u32>) {
        match old {
            ActiveHost::Attached {
                client,
                pid,
                events,
                ..
            } => {
                if new_pid != Some(pid) {
                    let owned = self.take_owned_host_matching(pid);
                    self.stop_owned_host(Some(&client), owned);
                }
                events.halt();
            }
            ActiveHost::Disconnected { .. } => {}
        }
    }

    fn to_desktop_bootstrap(
        &self,
        state: &HostConnectionState,
        bootstrap: &HostBootstrap,
    ) -> BootstrapState {
        BootstrapState {
            canonical: bootstrap.canonical.clone(),
            project_state: bootstrap.project_state.clone(),
            plugin_catalog: bootstrap.plugin_catalog.clone(),
            runtime_started: bootstrap.runtime_started,
            runtime_startup_finished: bootstrap.runtime_startup_finished,
            recovered: bootstrap.recovered,
            safe_mode: bootstrap.safe_mode,
            native_available: true,
            data_root: bootstrap.data_root.to_string_lossy().into_owned(),
            vst3_root: default_vst3_root(),
            score_sync: bootstrap.score_sync.clone(),
            host_connection: state.clone(),
        }
    }
}

fn connect_owned_host_endpoint(data_root: &Path, pid: u32) -> Option<LocalHostClient> {
    match LocalHostClient::connect_data_root(data_root) {
        Ok(client) if client.descriptor().pid == pid => Some(client),
        Ok(client) => {
            tracing::warn!(
                pid,
                connected_pid = client.descriptor().pid,
                "Managed Host control endpoint belongs to another process; skipping shutdown request"
            );
            None
        }
        Err(error) => {
            tracing::warn!(
                pid,
                %error,
                "Managed Host control endpoint could not be connected for shutdown"
            );
            None
        }
    }
}

fn force_stop_owned_host(owned: &mut OwnedHost, pid: u32) {
    if let Err(error) = owned.child.kill()
        && !matches!(owned.child.try_wait(), Ok(Some(_)))
    {
        tracing::warn!(pid, %error, "Managed Host process could not be terminated");
    }
    if let Err(error) = owned.child.wait() {
        tracing::warn!(pid, %error, "Managed Host process could not be reaped");
    }
}

fn request_host_status(client: &LocalHostClient) -> Result<(), String> {
    let response = client
        .request(
            &ControlCommand::from(RuntimeCommand::HostStatus(EmptyParams::default())).into_request(
                format!("desktop-status-{}", new_instance_id()),
                RequestOrigin::Person,
            ),
        )
        .map_err(|error| error.to_string())?;
    match response_output(response).map_err(|error| error.to_string())? {
        ControlOutput::HostStatus(_) => Ok(()),
        output => Err(unexpected_output(output).to_string()),
    }
}

fn send_host_shutdown(client: &LocalHostClient) -> Result<(), String> {
    let response = client
        .request(
            &ControlCommand::from(RuntimeCommand::HostShutdown(EmptyParams::default()))
                .into_request(
                    format!("desktop-shutdown-{}", new_instance_id()),
                    RequestOrigin::Person,
                ),
        )
        .map_err(|error| error.to_string())?;
    response_output(response)
        .map(|_| ())
        .map_err(|error| error.to_string())
}

#[cfg(windows)]
fn runs_from_install_directory(pid: u32, install_directory: &Path) -> Result<bool, String> {
    let executable = process_executable(pid)?;
    Ok(executable
        .parent()
        .is_some_and(|directory| same_directory(directory, install_directory)))
}

#[cfg(windows)]
fn same_directory(left: &Path, right: &Path) -> bool {
    let left = left.to_string_lossy();
    let right = right.to_string_lossy();
    left.eq_ignore_ascii_case(&right)
}

#[cfg(windows)]
fn external_install_host_error(instance_id: &str, pid: u32) -> String {
    format!(
        "Riffra Host {instance_id} (PID {pid}) is running from the installation directory. Stop it before installing an update (for example: riffra --host {instance_id} host shutdown)."
    )
}

#[cfg(windows)]
fn reject_external_install_hosts(
    registry: &LocalHostRegistry,
    managed_pid: Option<u32>,
    install_directory: &Path,
) -> Result<(), String> {
    for registration in registry
        .entries()
        .map_err(|error| format!("Riffra Host registry could not be read: {error}"))?
    {
        if !riffra_control::process_is_alive(registration.pid)
            || Some(registration.pid) == managed_pid
        {
            continue;
        }
        match runs_from_install_directory(registration.pid, install_directory) {
            Ok(true) => {
                return Err(external_install_host_error(
                    &registration.instance_id,
                    registration.pid,
                ));
            }
            Ok(false) => {}
            Err(error) => {
                if riffra_control::process_is_alive(registration.pid) {
                    tracing::warn!(
                        pid = registration.pid,
                        %error,
                        "External Host process could not be inspected during update preflight; skipping it"
                    );
                }
            }
        }
    }
    Ok(())
}

fn response_output(response: ControlResponse) -> Result<ControlOutput, NativeCommandError> {
    if !response.ok {
        return Err(response.error.map_or_else(
            || NativeCommandError::command_failed("Host command failed"),
            protocol_failure,
        ));
    }
    let result = response
        .result
        .ok_or_else(|| protocol_violation("Host response did not contain a result"))?;
    ControlOutput::try_from(result)
        .map_err(|error| protocol_violation(format!("Host response could not be decoded: {error}")))
}

fn protocol_failure(error: ProtocolError) -> NativeCommandError {
    NativeCommandError {
        code: error.code.to_string(),
        message: error.message,
        details: error.details,
    }
}

fn unexpected_output(output: ControlOutput) -> NativeCommandError {
    let result_type = serde_json::to_value(output)
        .ok()
        .and_then(|value| value["type"].as_str().map(str::to_owned))
        .unwrap_or_default();
    protocol_violation(format!("Host returned an unexpected result: {result_type}"))
}

fn protocol_violation(message: impl Into<String>) -> NativeCommandError {
    NativeCommandError {
        code: "commandFailed".into(),
        message: message.into(),
        details: Some(json!({"kind": "protocolViolation"})),
    }
}

fn acquire_shutdown_barrier(barrier: &RwLock<()>) -> Option<RwLockWriteGuard<'_, ()>> {
    let deadline = Instant::now() + SHUTDOWN_BARRIER_TIMEOUT;
    loop {
        match barrier.try_write() {
            Ok(guard) => return Some(guard),
            Err(std::sync::TryLockError::Poisoned(_)) => return None,
            Err(std::sync::TryLockError::WouldBlock) => {
                if Instant::now() >= deadline {
                    return None;
                }
                thread::sleep(Duration::from_millis(10));
            }
        }
    }
}

fn is_telemetry_event(event: &str) -> bool {
    matches!(event, "audio-meters" | "transport-status")
}

fn default_vst3_root() -> String {
    #[cfg(windows)]
    {
        r"C:\Program Files\Common Files\VST3".into()
    }
    #[cfg(not(windows))]
    {
        "/usr/lib/vst3".into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use riffra_api::output::{
        ClientCanonicalState, HostStatus, ProjectState, ProjectSummary, RuntimeProjectionStatus,
        ScoreSyncStatus,
    };
    #[cfg(windows)]
    use riffra_control::LocalHostRegistration;
    use riffra_control::{
        CommandResult, ControlRequest, EndpointDescriptor, ErrorCode, HelloRequest, HelloResponse,
        LocalControlEndpoint, ProtocolError, publish_endpoint, transport,
    };
    use riffra_core::{CreativeSession, HistoryState, Origin, RevisionMeta, WorkState};
    use std::path::Path;
    use std::sync::atomic::AtomicUsize;
    use std::thread::JoinHandle;
    use std::time::Instant;

    #[derive(Clone, Debug)]
    enum RecordedEvent {
        ConnectionChanged {
            generation: u64,
            canonical_sequence: u64,
        },
        Invalidated {
            generation: u64,
        },
    }

    #[derive(Default)]
    struct RecordedOutlet {
        events: Mutex<Vec<RecordedEvent>>,
    }

    impl RecordedOutlet {
        fn events(&self) -> Vec<RecordedEvent> {
            self.events
                .lock()
                .expect("outlet lock was poisoned")
                .clone()
        }
    }

    impl ConnectionEventOutlet for RecordedOutlet {
        fn emit_host_event(&self, _event: &str, _payload: Value) {}

        fn emit_connection_changed(&self, connection: &HostConnectionBootstrap) {
            self.events.lock().expect("outlet lock was poisoned").push(
                RecordedEvent::ConnectionChanged {
                    generation: connection.state.generation,
                    canonical_sequence: connection.bootstrap.canonical.sequence,
                },
            );
        }

        fn emit_invalidated(
            &self,
            state: &HostConnectionState,
            _bootstrap: Option<&BootstrapState>,
        ) {
            self.events.lock().expect("outlet lock was poisoned").push(
                RecordedEvent::Invalidated {
                    generation: state.generation,
                },
            );
        }
    }

    fn temp_root(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "riffra-desktop-host-{tag}-{}-{}",
            std::process::id(),
            new_instance_id()
        ))
    }

    fn test_bootstrap(data_root: &Path) -> HostBootstrap {
        let session = CreativeSession::new(0);
        let work = WorkState::for_song(&session);
        let canonical = ClientCanonicalState {
            project_id: "project-test".into(),
            session,
            work,
            sequence: 0,
            history: HistoryState {
                can_undo: false,
                can_redo: false,
                head: RevisionMeta {
                    number: 1,
                    created_at_ms: 0,
                    origin: Origin::Person,
                    action: "project.create".into(),
                    coalesce: None,
                    project_name: None,
                },
                score_base: None,
                unreflected: false,
            },
            plugin_state_hashes: Default::default(),
        };
        HostBootstrap {
            canonical,
            project_state: ProjectState {
                active_project_id: "project-test".into(),
                projects: vec![ProjectSummary {
                    project_id: "project-test".into(),
                    name: "Test Project".into(),
                    updated_at_ms: 0,
                    error: None,
                }],
            },
            plugin_catalog: Vec::new(),
            runtime_started: true,
            runtime_startup_finished: true,
            runtime_projection: RuntimeProjectionStatus::default(),
            audio_status: Default::default(),
            recovered: false,
            safe_mode: true,
            data_root: data_root.to_path_buf(),
            score_sync: ScoreSyncStatus::default(),
        }
    }

    struct FakeHost {
        descriptor: EndpointDescriptor,
        stop: Arc<AtomicBool>,
        shutdown_requests: Arc<AtomicUsize>,
        thread: Option<JoinHandle<()>>,
    }

    impl FakeHost {
        fn start(data_root: &Path, pid: u32) -> Self {
            let descriptor = EndpointDescriptor::for_data_root(data_root, new_instance_id(), pid);
            publish_endpoint(data_root, &descriptor).expect("fake Host endpoint should publish");
            let listener = transport::LocalControlListener::bind(descriptor.endpoint())
                .expect("fake Host listener should bind");
            let stop = Arc::new(AtomicBool::new(false));
            let shutdown_requests = Arc::new(AtomicUsize::new(0));
            let bootstrap = test_bootstrap(data_root);
            let thread = {
                let descriptor = descriptor.clone();
                let stop = Arc::clone(&stop);
                let shutdown_requests = Arc::clone(&shutdown_requests);
                thread::Builder::new()
                    .name("riffra-desktop-fake-host".into())
                    .spawn(move || {
                        let mut listener = listener;
                        while !stop.load(Ordering::Acquire) {
                            match listener.accept() {
                                Ok(stream) => {
                                    let descriptor = descriptor.clone();
                                    let bootstrap = bootstrap.clone();
                                    let stop = Arc::clone(&stop);
                                    let shutdown_requests = Arc::clone(&shutdown_requests);
                                    let _ = thread::Builder::new()
                                        .name("riffra-desktop-fake-host-client".into())
                                        .spawn(move || {
                                            serve_fake_connection(
                                                stream,
                                                &descriptor,
                                                &bootstrap,
                                                &stop,
                                                &shutdown_requests,
                                            );
                                        });
                                }
                                Err(error) => {
                                    if stop.load(Ordering::Acquire) {
                                        break;
                                    }
                                    tracing::debug!(%error, "fake Host accept failed");
                                }
                            }
                        }
                    })
                    .expect("fake Host listener thread should start")
            };
            Self {
                descriptor,
                stop,
                shutdown_requests,
                thread: Some(thread),
            }
        }

        fn endpoint(&self) -> &LocalControlEndpoint {
            self.descriptor.endpoint()
        }
    }

    impl Drop for FakeHost {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Release);
            let _ = transport::connect(self.endpoint());
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }

    fn serve_fake_connection(
        mut stream: Box<dyn transport::ReadWrite>,
        descriptor: &EndpointDescriptor,
        bootstrap: &HostBootstrap,
        stop: &AtomicBool,
        shutdown_requests: &AtomicUsize,
    ) {
        let hello: HelloRequest = match transport::read_frame(&mut *stream) {
            Ok(hello) => hello,
            Err(_) => return,
        };
        if transport::write_frame(
            &mut *stream,
            &HelloResponse::new(&descriptor.instance_id, descriptor.pid),
        )
        .is_err()
        {
            return;
        }
        match hello.role {
            riffra_control::ConnectionRole::Command => {
                while !stop.load(Ordering::Acquire) {
                    match stream.wait_readable(Duration::from_millis(50)) {
                        Ok(true) => {}
                        Ok(false) => continue,
                        Err(_) => return,
                    }
                    let request: ControlRequest = match transport::read_frame(&mut *stream) {
                        Ok(request) => request,
                        Err(_) => return,
                    };
                    let response = match request.command.as_str() {
                        "host.status" => ControlResponse::success(
                            request.request_id,
                            0,
                            CommandResult::from(ControlOutput::HostStatus(HostStatus {
                                instance_id: descriptor.instance_id.clone(),
                                pid: descriptor.pid,
                                safe_mode: true,
                                data_root: bootstrap.data_root.to_string_lossy().into_owned(),
                                runtime_generation: 1,
                            })),
                        ),
                        "host.bootstrap" => ControlResponse::success(
                            request.request_id,
                            0,
                            CommandResult::from(ControlOutput::HostBootstrap(Box::new(
                                bootstrap.clone(),
                            ))),
                        ),
                        "host.shutdown" => {
                            shutdown_requests.fetch_add(1, Ordering::AcqRel);
                            ControlResponse::success(
                                request.request_id,
                                0,
                                CommandResult::from(ControlOutput::Ok(())),
                            )
                        }
                        _ => ControlResponse::failure(
                            request.request_id,
                            Some(0),
                            ProtocolError::new(ErrorCode::InvalidRequest, "unknown fake command"),
                        ),
                    };
                    if transport::write_frame(&mut *stream, &response).is_err() {
                        return;
                    }
                }
            }
            riffra_control::ConnectionRole::Events => {
                while !stop.load(Ordering::Acquire) {
                    match stream.wait_readable(Duration::from_millis(50)) {
                        Ok(true) | Err(_) => return,
                        Ok(false) => {}
                    }
                }
            }
        }
    }

    fn settings(data_root: PathBuf) -> DesktopHostSettings {
        DesktopHostSettings {
            built_in_instruments_root: data_root.clone(),
            showcase_resources_root: data_root.clone(),
            data_root,
            safe_mode: true,
            riffra_binary: PathBuf::from("missing-riffra"),
            engine_binary: PathBuf::from("missing-engine"),
        }
    }

    #[test]
    fn desktop_attaches_to_a_running_host_and_keeps_it_alive_on_exit() {
        // Arrange
        let data_root = temp_root("attach");
        std::fs::create_dir_all(&data_root).unwrap();
        let registry_root = temp_root("attach-registry");
        let pid = std::process::id();
        let host = FakeHost::start(&data_root, pid);
        let outlet = Arc::new(RecordedOutlet::default());

        // Act
        let manager = HostConnectionManager::start(
            Arc::clone(&outlet) as Arc<dyn ConnectionEventOutlet>,
            settings(data_root.clone()),
            LocalHostRegistry::at(&registry_root),
        )
        .unwrap();
        let connected = manager.state();
        let bootstrap = manager.desktop_bootstrap().unwrap();
        let status = manager
            .dispatch(ControlCommand::from(RuntimeCommand::HostStatus(
                EmptyParams::default(),
            )))
            .unwrap();
        manager.shutdown();

        // Assert
        assert_eq!(connected.mode, HostConnectionMode::Attached);
        assert_eq!(connected.pid, Some(pid));
        assert_eq!(bootstrap.canonical.sequence, 0);
        assert!(matches!(status, ControlOutput::HostStatus(_)));
        assert_eq!(manager.state().mode, HostConnectionMode::Disconnected);
        assert_eq!(host.shutdown_requests.load(Ordering::Acquire), 0);
        assert!(outlet.events().iter().any(|event| matches!(
            event,
            RecordedEvent::ConnectionChanged {
                generation: 1,
                canonical_sequence: 0
            }
        )));
        let client = LocalHostClient::connect_data_root(&data_root).unwrap();
        let response = client
            .request(&ControlRequest::new(
                "still-alive",
                RequestOrigin::Person,
                "host.status",
                json!({}),
            ))
            .unwrap();
        assert!(response.ok);
        drop(host);
        let _ = std::fs::remove_dir_all(data_root);
        let _ = std::fs::remove_dir_all(registry_root);
    }

    #[test]
    fn a_host_event_disconnect_moves_the_desktop_to_disconnected() {
        // Arrange
        let data_root = temp_root("disconnect");
        std::fs::create_dir_all(&data_root).unwrap();
        let registry_root = temp_root("disconnect-registry");
        let host = FakeHost::start(&data_root, std::process::id());
        let outlet = Arc::new(RecordedOutlet::default());
        let manager = HostConnectionManager::start(
            Arc::clone(&outlet) as Arc<dyn ConnectionEventOutlet>,
            settings(data_root.clone()),
            LocalHostRegistry::at(&registry_root),
        )
        .unwrap();

        // Act
        drop(host);
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if manager.state().mode == HostConnectionMode::Disconnected {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "Desktop did not observe Host removal"
            );
            thread::sleep(Duration::from_millis(25));
        }

        // Assert
        let state = manager.state();
        assert_eq!(state.pid, Some(std::process::id()));
        assert!(state.reason.is_some());
        assert!(outlet.events().iter().any(|event| matches!(
            event,
            RecordedEvent::Invalidated { generation } if *generation == state.generation
        )));
        manager.shutdown();
        let _ = std::fs::remove_dir_all(data_root);
        let _ = std::fs::remove_dir_all(registry_root);
    }

    #[test]
    fn shutdown_connection_requires_the_owned_host_pid() {
        // Arrange
        let data_root = temp_root("owned-pid");
        std::fs::create_dir_all(&data_root).unwrap();
        let pid = std::process::id();
        let host = FakeHost::start(&data_root, pid);

        // Act / Assert
        assert!(connect_owned_host_endpoint(&data_root, pid).is_some());
        assert!(connect_owned_host_endpoint(&data_root, pid.wrapping_add(1)).is_none());
        drop(host);
        let _ = std::fs::remove_dir_all(data_root);
    }

    #[cfg(windows)]
    #[test]
    fn update_preflight_rejects_external_hosts_from_the_install_directory() {
        // Arrange
        let registry_root = temp_root("update-registry");
        let registry = LocalHostRegistry::at(&registry_root);
        let pid = std::process::id();
        let descriptor = EndpointDescriptor::new("external-instance", pid);
        registry
            .register(&LocalHostRegistration::from_descriptor(
                &registry_root,
                &descriptor,
                riffra_core::now_ms(),
            ))
            .unwrap();
        let install_directory = std::env::current_exe()
            .unwrap()
            .parent()
            .unwrap()
            .to_path_buf();

        // Act
        let external = reject_external_install_hosts(&registry, None, &install_directory);
        let managed = reject_external_install_hosts(&registry, Some(pid), &install_directory);

        // Assert
        let error = external.unwrap_err();
        assert!(error.contains("external-instance"));
        assert!(error.contains("host shutdown"));
        assert!(managed.is_ok());
        let _ = std::fs::remove_dir_all(registry_root);
    }
}
