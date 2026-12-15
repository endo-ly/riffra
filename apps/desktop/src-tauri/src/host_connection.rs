//! Desktop-side ownership and routing for the currently connected Host.

use crate::model::BootstrapState;
use riffra_control::{
    ControlResponse, HostEventFrame, LocalHostClient, LocalHostDiscovery,
    LocalHostEventStreamHandle, LocalHostRegistry, ProtocolError, RequestOrigin, new_instance_id,
};
use riffra_runtime::api::output::{AudioState, HostInfo};
use riffra_runtime::api::params::EmptyParams;
use riffra_runtime::api::{
    CommandDecodeError, CommandScope, ControlCommand, ControlOutput, ProjectCommand, RuntimeCommand,
};
use riffra_runtime::{
    DawHost, HostBootstrap, HostConfig, HostError, HostEvent, HostEventSink, RuntimeBinaries,
};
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

/// Time shutdown waits for an in-flight Host command before letting the
/// process exit without a graceful Host teardown.
const SHUTDOWN_BARRIER_TIMEOUT: Duration = Duration::from_secs(10);

/// The kind of Host currently used by the Desktop shell.
#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq, TS)]
#[serde(rename_all = "lowercase")]
pub enum HostConnectionMode {
    Embedded,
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

/// A Host target selected by the Desktop Host Selector.
#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq, TS)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum HostTarget {
    Embedded,
    Registration { instance_id: String },
    DataRoot { data_root: String },
}

/// One verified Host available to the Desktop Host Selector.
#[derive(Clone, Debug, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct LocalHostInfo {
    pub instance_id: String,
    pub pid: u32,
    pub data_root: String,
    pub started_at_ms: u64,
    pub project_name: Option<String>,
    pub safe_mode: bool,
    pub status: String,
}

/// The new Host state and bootstrap returned after a successful switch.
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
    Embedded {
        host: DawHost,
        generation: u64,
    },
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
            Self::Embedded { host, generation } => HostConnectionState {
                mode: HostConnectionMode::Embedded,
                generation: *generation,
                data_root: Some(host.data_root().to_string_lossy().into_owned()),
                instance_id: Some(host.identity().instance_id.clone()),
                pid: Some(host.identity().pid),
                reason: None,
            },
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

/// Boundary that delivers generation-aware connection events to the shell,
/// kept abstract so the switching logic is testable without a Tauri app.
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
        let _ = self.app.emit("host-connection-changed", connection);
    }

    fn emit_invalidated(&self, state: &HostConnectionState, bootstrap: Option<&BootstrapState>) {
        let _ = self.app.emit(
            "host-connection-changed",
            HostConnectionChangedEvent {
                state: state.clone(),
                bootstrap: bootstrap.cloned(),
            },
        );
    }
}

/// Converts Host events from every source into generation-aware shell events.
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
                } else {
                    if let Some(previous) = queue
                        .iter_mut()
                        .rev()
                        .find(|previous| previous.event == frame.event)
                    {
                        *previous = frame;
                    }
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

    fn emit_host_event(&self, generation: u64, event: HostEvent) {
        match event.to_control_frame() {
            Ok(frame) => self.receive(generation, frame),
            Err(error) => tracing::error!(%error, "Host event could not be encoded"),
        }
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

struct EmbeddedEventSink {
    router: Arc<DesktopEventRouter>,
    generation: u64,
}

impl HostEventSink for EmbeddedEventSink {
    fn emit(&self, event: HostEvent) {
        self.router.emit_host_event(self.generation, event);
    }
}

/// Coordinates Embedded, Attached, and Disconnected Host lifecycles.
pub struct HostConnectionManager {
    active: RwLock<ActiveHost>,
    bootstrap: RwLock<Option<HostBootstrap>>,
    operation_barrier: RwLock<()>,
    switch_mutex: Mutex<()>,
    next_generation: AtomicU64,
    settings: EmbeddedHostSettings,
    registry: LocalHostRegistry,
    router: Arc<DesktopEventRouter>,
    messages: Sender<ConnectionMessage>,
}

#[derive(Clone)]
pub struct EmbeddedHostSettings {
    pub data_root: PathBuf,
    pub built_in_instruments_root: PathBuf,
    pub showcase_resources_root: PathBuf,
    pub safe_mode: bool,
    pub binaries: RuntimeBinaries,
}

impl HostConnectionManager {
    /// Creates the manager and starts the Desktop's initial Host.
    pub fn open(app: AppHandle, settings: EmbeddedHostSettings) -> Result<Arc<Self>, String> {
        Self::start(
            Arc::new(TauriConnectionOutlet { app }),
            settings,
            LocalHostRegistry::current_user(),
        )
    }

    fn start(
        outlet: Arc<dyn ConnectionEventOutlet>,
        settings: EmbeddedHostSettings,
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
            switch_mutex: Mutex::new(()),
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
        let generation = 1;
        let prepared = match self.prepare_embedded(generation) {
            Ok(prepared) => prepared,
            Err(HostError::DataRootInUse) => {
                // The Desktop Data Root is owned by a live external Host;
                // attach to it instead of opening the root again.
                self.prepare_attached_data_root(&self.settings.data_root, generation)
                    .map_err(|attach_error| {
                        format!(
                            "Desktop Data Root is owned by another Host, but that Host could not be attached: {attach_error}"
                        )
                    })?
            }
            Err(error) => return Err(error.to_string()),
        };
        let (_, old) = self.install_prepared(prepared)?;
        shutdown_old(old);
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
        let Ok(_switch) = self.switch_mutex.lock() else {
            return;
        };
        let Ok(_write) = self.operation_barrier.write() else {
            return;
        };
        let mut active = self
            .active
            .write()
            .expect("Host connection lock was poisoned");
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
        let disconnected_generation = self.allocate_generation();
        let previous = std::mem::replace(
            &mut *active,
            ActiveHost::Disconnected {
                data_root: None,
                instance_id: None,
                pid: None,
                generation: disconnected_generation,
                reason: reason.clone(),
            },
        );
        let (data_root, instance_id, pid, events) = match previous {
            ActiveHost::Attached {
                data_root,
                instance_id,
                pid,
                events,
                ..
            } => (Some(data_root), Some(instance_id), Some(pid), Some(events)),
            other => {
                *active = other;
                return;
            }
        };
        if let ActiveHost::Disconnected {
            data_root: disconnected_root,
            instance_id: disconnected_instance,
            pid: disconnected_pid,
            ..
        } = &mut *active
        {
            *disconnected_root = data_root;
            *disconnected_instance = instance_id;
            *disconnected_pid = pid;
        }
        let state = active.state();
        drop(active);
        drop(_write);
        if let Some(events) = events {
            events.halt();
        }
        let bootstrap = self.desktop_bootstrap().ok();
        self.router
            .invalidate(state.generation, &state, bootstrap.as_ref());
    }

    fn install_prepared(
        &self,
        mut prepared: PreparedHost,
    ) -> Result<(HostConnectionBootstrap, ActiveHost), String> {
        let state = prepared.active.state();
        let generation = state.generation;
        let result = (|| {
            let reader_status_guard = prepared.reader_error.as_ref().map(|status| {
                status
                    .lock()
                    .expect("Host event reader status was poisoned")
            });
            if let Some(error) = reader_status_guard
                .as_ref()
                .and_then(|status| (**status).clone())
            {
                return Err(format!("Host event connection failed: {error}"));
            }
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
                shutdown_old(prepared.active);
                Err(error)
            }
        }
    }

    fn prepare_embedded(&self, generation: u64) -> Result<PreparedHost, HostError> {
        let host = DawHost::open(
            HostConfig {
                data_root: self.settings.data_root.clone(),
                built_in_instruments_root: self.settings.built_in_instruments_root.clone(),
                showcase_resources_root: self.settings.showcase_resources_root.clone(),
                safe_mode: self.settings.safe_mode,
                binaries: self.settings.binaries.clone(),
            },
            Arc::new(EmbeddedEventSink {
                router: Arc::clone(&self.router),
                generation,
            }),
        )?;
        let bootstrap = match host.bootstrap() {
            Ok(bootstrap) => bootstrap,
            Err(error) => {
                host.shutdown();
                return Err(error);
            }
        };
        Ok(PreparedHost {
            active: ActiveHost::Embedded { host, generation },
            bootstrap,
            reader_error: None,
        })
    }

    fn prepare_attached_data_root(
        self: &Arc<Self>,
        data_root: &Path,
        generation: u64,
    ) -> Result<PreparedHost, String> {
        let client =
            LocalHostClient::connect_data_root(data_root).map_err(|error| error.to_string())?;
        self.prepare_attached(client, data_root.to_path_buf(), generation)
    }

    fn prepare_attached(
        self: &Arc<Self>,
        client: LocalHostClient,
        data_root: PathBuf,
        generation: u64,
    ) -> Result<PreparedHost, String> {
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

    fn prepare_target(
        self: &Arc<Self>,
        target: HostTarget,
        generation: u64,
    ) -> Result<PreparedHost, String> {
        match target {
            HostTarget::Embedded => self
                .prepare_embedded(generation)
                .map_err(|error| error.to_string()),
            HostTarget::DataRoot { data_root } => {
                self.prepare_attached_data_root(Path::new(&data_root), generation)
            }
            HostTarget::Registration { instance_id } => {
                let discovery = self
                    .registry
                    .discover(|registration| {
                        ControlCommand::from(RuntimeCommand::HostStatus(EmptyParams::default()))
                            .into_request(
                                format!("discovery-{}", registration.instance_id),
                                RequestOrigin::Person,
                            )
                    })
                    .map_err(|error| format!("Local Host discovery failed: {error}"))?
                    .into_iter()
                    .find(|host| host.registration.instance_id == instance_id)
                    .ok_or_else(|| format!("Local Host is no longer available: {instance_id}"))?;
                self.prepare_discovery(discovery, generation)
            }
        }
    }

    fn prepare_discovery(
        self: &Arc<Self>,
        discovery: LocalHostDiscovery,
        generation: u64,
    ) -> Result<PreparedHost, String> {
        self.prepare_attached(
            discovery.client,
            discovery.registration.data_root,
            generation,
        )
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

    /// Lists currently live Hosts after verifying their command handshake.
    pub fn list_local_hosts(&self) -> Result<Vec<LocalHostInfo>, String> {
        let current = self.state();
        let embedded_instance = (current.mode == HostConnectionMode::Embedded)
            .then_some(current.instance_id)
            .flatten();
        let discovered = self
            .registry
            .discover(|registration| {
                ControlCommand::from(RuntimeCommand::HostStatus(EmptyParams::default()))
                    .into_request(
                        format!("discovery-{}", registration.instance_id),
                        RequestOrigin::Person,
                    )
            })
            .map_err(|error| format!("Local Host discovery failed: {error}"))?;
        let mut hosts = Vec::new();
        for discovery in discovered.into_iter().filter(|host| {
            Some(host.registration.instance_id.as_str()) != embedded_instance.as_deref()
        }) {
            let instance_id = discovery.registration.instance_id.clone();
            let pid = discovery.registration.pid;
            match host_info(discovery) {
                Ok(info) => hosts.push(info),
                Err(error) => tracing::debug!(
                    %instance_id,
                    pid,
                    %error,
                    "Local Host info request failed; skipping Host"
                ),
            }
        }
        Ok(hosts)
    }

    /// Reports whether the currently connected Host is capturing input.
    fn current_recording_active(&self) -> Result<bool, String> {
        let active = self
            .active
            .read()
            .map_err(|_| "Host connection lock was poisoned".to_string())?;
        match &*active {
            ActiveHost::Embedded { host, .. } => Ok(host.recording_active()),
            ActiveHost::Attached { client, .. } => attached_recording_active(client),
            ActiveHost::Disconnected { .. } => Ok(false),
        }
    }

    /// Switches Hosts transactionally. The current Host remains active if prepare fails.
    ///
    /// Switching away would shut the current Host down mid-capture, so an
    /// active recording rejects the switch until the user stops it.
    pub fn switch(self: &Arc<Self>, target: HostTarget) -> Result<HostConnectionBootstrap, String> {
        let _switch = self
            .switch_mutex
            .lock()
            .map_err(|_| "Host switch lock was poisoned".to_string())?;
        ensure_no_active_recording(self.current_recording_active()?)?;
        let generation = self.allocate_generation();
        let prepared = match self.prepare_target(target, generation) {
            Ok(prepared) => prepared,
            Err(error) => {
                self.router.discard(generation);
                return Err(error);
            }
        };
        // Re-check after target preparation so a recording that started while
        // the target was bootstrapping cannot be cut off by the swap. The
        // attached Host query runs outside the operation barrier.
        if let Err(error) = self
            .current_recording_active()
            .and_then(ensure_no_active_recording)
        {
            self.router.discard(generation);
            shutdown_old(prepared.active);
            return Err(error);
        }
        let write = match self.operation_barrier.write() {
            Ok(write) => write,
            Err(_) => {
                self.router.discard(generation);
                shutdown_old(prepared.active);
                return Err("Host operation barrier was poisoned".into());
            }
        };
        let installed = self.install_prepared(prepared);
        drop(write);
        let (connection, old) = installed?;
        shutdown_old(old);
        Ok(connection)
    }

    /// Reconnects through the last Data Root rather than trusting an old endpoint.
    pub fn reconnect(self: &Arc<Self>) -> Result<HostConnectionBootstrap, String> {
        let state = self.state();
        let data_root = state
            .data_root
            .ok_or_else(|| "There is no Host Data Root to reconnect".to_string())?;
        self.switch(HostTarget::DataRoot { data_root })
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
        let (output, attached_generation) = {
            let active = self.active.read().map_err(|_| {
                NativeCommandError::command_failed("Host connection lock was poisoned")
            })?;
            match &*active {
                ActiveHost::Embedded { host, .. } => (
                    host.dispatch_command(
                        command,
                        RequestOrigin::Person,
                        expected_project_id.as_deref(),
                    )
                    .map(|(output, _sequence)| output)
                    .map_err(protocol_failure),
                    None,
                ),
                ActiveHost::Attached {
                    client, generation, ..
                } => {
                    let mut request = command.into_request(
                        format!("desktop-command-{}", new_instance_id()),
                        RequestOrigin::Person,
                    );
                    request.expected_project_id = expected_project_id;
                    match client.request(&request) {
                        Ok(response) => (response_output(response), None),
                        Err(error) => (
                            Err(NativeCommandError::host_unavailable(error.to_string())),
                            Some(*generation),
                        ),
                    }
                }
                ActiveHost::Disconnected { reason, .. } => (
                    Err(NativeCommandError::host_unavailable(format!(
                        "Host is disconnected: {reason}"
                    ))),
                    None,
                ),
            }
        };
        let output = match output {
            Ok(output) => output,
            Err(error) => {
                if let Some(generation) = attached_generation {
                    let _ = self.messages.send(ConnectionMessage::Disconnected {
                        generation,
                        reason: error.message.clone(),
                    });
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

    /// Reports whether the embedded Host requested Desktop process shutdown.
    pub fn shutdown_requested(&self) -> bool {
        self.active
            .read()
            .ok()
            .is_some_and(|active| match &*active {
                ActiveHost::Embedded { host, .. } => host.shutdown_requested(),
                _ => false,
            })
    }

    /// Shuts down only the Host owned by this Desktop process.
    ///
    /// The wait for in-flight commands is bounded so a destroyed window can
    /// never leave the Desktop process as a zombie behind one stuck command.
    pub fn shutdown(&self) {
        let Ok(_switch) = self.switch_mutex.lock() else {
            return;
        };
        let Some(_write) = acquire_shutdown_barrier(&self.operation_barrier) else {
            tracing::warn!("Desktop shutdown continued while a Host command was still running");
            return;
        };
        let Ok(mut active) = self.active.write() else {
            return;
        };
        let generation = active.state().generation;
        let previous = std::mem::replace(
            &mut *active,
            ActiveHost::Disconnected {
                data_root: None,
                instance_id: None,
                pid: None,
                generation,
                reason: "Desktop is shutting down".into(),
            },
        );
        drop(active);
        drop(_write);
        shutdown_old(previous);
    }

    pub(crate) fn desktop_bootstrap(&self) -> Result<BootstrapState, String> {
        let _read = self
            .operation_barrier
            .read()
            .map_err(|_| "Host operation barrier was poisoned".to_string())?;
        let state = self.active_state();
        let bootstrap = self.current_bootstrap_locked()?;
        *self
            .bootstrap
            .write()
            .map_err(|_| "Host bootstrap lock was poisoned".to_string())? = Some(bootstrap.clone());
        Ok(self.to_desktop_bootstrap(&state, &bootstrap))
    }

    fn current_bootstrap_locked(&self) -> Result<HostBootstrap, String> {
        let active = self
            .active
            .read()
            .map_err(|_| "Host connection lock was poisoned".to_string())?;
        match &*active {
            ActiveHost::Embedded { host, .. } => {
                host.bootstrap().map_err(|error| error.to_string())
            }
            ActiveHost::Attached {
                client, generation, ..
            } => match self.request_bootstrap(client) {
                Ok(bootstrap) => Ok(bootstrap),
                Err(BootstrapRequestError::Connection(error)) => {
                    let _ = self.messages.send(ConnectionMessage::Disconnected {
                        generation: *generation,
                        reason: error.clone(),
                    });
                    Err(error)
                }
                Err(error) => Err(error.to_string()),
            },
            ActiveHost::Disconnected { .. } => self
                .bootstrap
                .read()
                .map_err(|_| "Host bootstrap lock was poisoned".to_string())?
                .clone()
                .ok_or_else(|| "Host is disconnected and has no bootstrap".to_string()),
        }
    }

    fn allocate_generation(&self) -> u64 {
        self.next_generation
            .fetch_add(1, Ordering::AcqRel)
            .saturating_add(1)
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

fn shutdown_old(active: ActiveHost) {
    match active {
        ActiveHost::Embedded { host, .. } => host.shutdown(),
        ActiveHost::Attached { events, .. } => events.halt(),
        ActiveHost::Disconnected { .. } => {}
    }
}

/// Rejects a Host switch while the current Host is capturing input.
fn ensure_no_active_recording(recording_active: bool) -> Result<(), String> {
    if recording_active {
        Err("Stop recording before switching Hosts.".into())
    } else {
        Ok(())
    }
}

/// Queries one attached Host for its native recording state.
fn attached_recording_active(client: &LocalHostClient) -> Result<bool, String> {
    let response = client
        .request(
            &ControlCommand::from(ProjectCommand::ProjectList(EmptyParams {})).into_request(
                format!("desktop-recording-project-{}", new_instance_id()),
                RequestOrigin::Person,
            ),
        )
        .map_err(|error| error.to_string())?;
    let project_id = match response_output(response).map_err(|error| error.to_string())? {
        ControlOutput::ProjectState(state) => state.active_project_id,
        other => return Err(unexpected_output(other).to_string()),
    };
    let mut request = ControlCommand::from(RuntimeCommand::RecordStatus(EmptyParams {}))
        .into_request(
            format!("desktop-recording-status-{}", new_instance_id()),
            RequestOrigin::Person,
        );
    request.expected_project_id = Some(project_id);
    let response = client
        .request(&request)
        .map_err(|error| error.to_string())?;
    match response_output(response).map_err(|error| error.to_string())? {
        ControlOutput::AudioStatus(status) => {
            Ok(status.recording.active || status.recording.processing)
        }
        other => Err(unexpected_output(other).to_string()),
    }
}

fn host_info(discovery: LocalHostDiscovery) -> Result<LocalHostInfo, String> {
    let registration = discovery.registration;
    let response = discovery
        .client
        .request(
            &ControlCommand::from(RuntimeCommand::HostInfo(EmptyParams {})).into_request(
                format!("desktop-info-{}", new_instance_id()),
                RequestOrigin::Person,
            ),
        )
        .map_err(|error| error.to_string())?;
    let info: HostInfo = match response_output(response)? {
        ControlOutput::HostInfo(info) => info,
        output => return Err(unexpected_output(output).to_string()),
    };
    Ok(LocalHostInfo {
        instance_id: registration.instance_id,
        pid: registration.pid,
        data_root: registration.data_root.to_string_lossy().into_owned(),
        started_at_ms: registration.started_at_ms,
        project_name: info.project_name,
        safe_mode: info.safe_mode,
        status: display_runtime_state(info.runtime_state).into(),
    })
}

/// Maps the Host runtime state onto the Host Selector's display vocabulary.
fn display_runtime_state(state: AudioState) -> &'static str {
    match state {
        AudioState::Faulted => "Faulted",
        AudioState::Muted => "Muted",
        AudioState::Starting => "Starting",
        AudioState::Offline => "Offline",
        AudioState::Ready => "Ready",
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
    use riffra_control::{
        CommandResult, ConnectionRole, ControlRequest, ControlResponse, EndpointDescriptor,
        ErrorCode, HelloRequest, HelloResponse, LocalHostRegistration, ProtocolError, now_ms,
        read_endpoint,
    };
    use riffra_runtime::NoopHostEventSink;
    use std::time::Instant;

    #[derive(Clone, Debug)]
    enum RecordedEvent {
        Frame {
            payload: Value,
        },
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
        fn emit_host_event(&self, _event: &str, payload: Value) {
            self.events
                .lock()
                .expect("outlet lock was poisoned")
                .push(RecordedEvent::Frame { payload });
        }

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
        let instance = new_instance_id();
        std::env::temp_dir().join(format!(
            "riffra-hcm-{tag}-{}-{instance}",
            std::process::id()
        ))
    }

    fn offline_binaries(root: &Path) -> RuntimeBinaries {
        RuntimeBinaries::new(
            root.join("riffra-audio"),
            root.join("riffra-plugin-scan"),
            root.join("riffra-render"),
            root.join("sonalloy"),
        )
    }

    fn prepare_built_in_resource_root(root: &Path) {
        std::fs::create_dir_all(root).expect("the test resource root should be created");
        std::fs::write(
            root.join("manifest.json"),
            br#"{"sourceRelease":"vtest","presets":[]}"#,
        )
        .expect("the test resource manifest should be written");
    }

    fn test_manager(tag: &str) -> (Arc<HostConnectionManager>, Arc<RecordedOutlet>) {
        let outlet = Arc::new(RecordedOutlet::default());
        let data_root = temp_root(&format!("{tag}-embedded"));
        prepare_built_in_resource_root(&data_root);
        let binaries = offline_binaries(&data_root);
        let manager = HostConnectionManager::start(
            Arc::clone(&outlet) as Arc<dyn ConnectionEventOutlet>,
            EmbeddedHostSettings {
                built_in_instruments_root: data_root.clone(),
                showcase_resources_root: data_root.clone(),
                data_root,
                safe_mode: true,
                binaries,
            },
            LocalHostRegistry::at(temp_root(&format!("{tag}-registry"))),
        )
        .expect("the embedded Host should start in Safe Mode");
        (manager, outlet)
    }

    fn standalone_host(tag: &str) -> DawHost {
        let root = temp_root(tag);
        prepare_built_in_resource_root(&root);
        let binaries = offline_binaries(&root);
        DawHost::open(
            HostConfig {
                data_root: root.clone(),
                showcase_resources_root: root.clone(),
                built_in_instruments_root: root.clone(),
                safe_mode: true,
                binaries,
            },
            Arc::new(NoopHostEventSink),
        )
        .expect("a Safe Mode Host should start without native binaries")
    }

    fn register_host(manager: &HostConnectionManager, host: &DawHost) {
        let data_root = host.data_root().to_path_buf();
        let descriptor = read_endpoint(&data_root).expect("the Host publishes its endpoint");
        manager
            .registry
            .register(&LocalHostRegistration::from_descriptor(
                data_root,
                &descriptor,
                now_ms(),
            ))
            .expect("the test registry should accept the Host");
    }

    fn info_failing_host_server(descriptor: EndpointDescriptor) -> thread::JoinHandle<()> {
        let mut listener =
            riffra_control::transport::LocalControlListener::bind(descriptor.endpoint())
                .expect("the fake Host endpoint should bind");
        let instance_id = descriptor.instance_id;
        let pid = descriptor.pid;
        thread::spawn(move || {
            for _ in 0..2 {
                let mut stream = listener
                    .accept()
                    .expect("the fake Host should accept a client");
                let hello: HelloRequest =
                    riffra_control::transport::read_frame(&mut *stream).expect("hello request");
                assert_eq!(hello.message_type, "hello");
                assert_eq!(hello.role, ConnectionRole::Command);
                riffra_control::transport::write_frame(
                    &mut *stream,
                    &HelloResponse::new(&instance_id, pid),
                )
                .expect("hello response");

                let request: ControlRequest =
                    riffra_control::transport::read_frame(&mut *stream).expect("control request");
                let response = if request.command == "host.status" {
                    ControlResponse::success(
                        request.request_id,
                        0,
                        CommandResult {
                            result_type: "hostStatus".into(),
                            value: json!({"instanceId": instance_id.clone(), "pid": pid}),
                        },
                    )
                } else {
                    assert_eq!(request.command, "host.info");
                    ControlResponse::failure(
                        request.request_id,
                        Some(0),
                        ProtocolError::new(ErrorCode::HostUnavailable, "Host info is unavailable"),
                    )
                };
                riffra_control::transport::write_frame(&mut *stream, &response)
                    .expect("control response");
            }
        })
    }

    fn host_status_ok(root: &Path) -> bool {
        LocalHostClient::connect_data_root(root)
            .and_then(|client| {
                client.request(&ControlRequest::new(
                    format!("status-{}", new_instance_id()),
                    RequestOrigin::Person,
                    "host.status",
                    json!({}),
                ))
            })
            .map(|response| response.ok)
            .unwrap_or(false)
    }

    fn add_track(name: &str) -> ControlCommand {
        riffra_runtime::api::CanonicalCommand::TrackAdd(
            riffra_runtime::api::params::TrackAddParams {
                name: name.into(),
                kind: riffra_core::TrackKind::Instrument,
            },
        )
        .into()
    }

    fn cleanup(paths: &[PathBuf]) {
        for path in paths {
            let _ = std::fs::remove_dir_all(path);
        }
    }

    #[test]
    fn unknown_command_at_desktop_boundary_reports_command_path() {
        // Arrange
        let command = ControlCommand::decode("missing.command", json!({}));

        // Act
        let error = command.map_err(NativeCommandError::from).unwrap_err();

        // Assert
        assert_eq!(error.code, "invalidRequest");
        assert_eq!(error.details.unwrap()["path"], "/command");
    }

    #[test]
    fn switches_between_embedded_and_attached_hosts_transactionally() {
        let (manager, outlet) = test_manager("cycle");
        let host_a = standalone_host("cycle-a");
        let host_b = standalone_host("cycle-b");
        register_host(&manager, &host_a);
        register_host(&manager, &host_b);
        let embedded_root = manager.settings.data_root.clone();

        let initial = manager.state();
        assert_eq!(initial.mode, HostConnectionMode::Embedded);

        let to_a = manager
            .switch(HostTarget::Registration {
                instance_id: host_a.identity().instance_id.clone(),
            })
            .unwrap();
        assert_eq!(to_a.state.mode, HostConnectionMode::Attached);
        assert_eq!(to_a.state.generation, 2);
        assert_eq!(
            to_a.state.instance_id.as_deref(),
            Some(host_a.identity().instance_id.as_str())
        );
        assert_eq!(
            to_a.state.data_root.as_deref(),
            Some(host_a.data_root().to_string_lossy().as_ref())
        );
        // The WebView learned about the new generation together with the
        // attached Host's own canonical sequence.
        assert!(outlet.events().iter().any(|event| matches!(
            event,
            RecordedEvent::ConnectionChanged {
                generation: 2,
                canonical_sequence: 0
            }
        )));
        manager.dispatch(add_track("Routed to A")).unwrap();

        let to_b = manager
            .switch(HostTarget::Registration {
                instance_id: host_b.identity().instance_id.clone(),
            })
            .unwrap();
        assert_eq!(to_b.state.generation, 3);
        assert_eq!(
            to_b.state.instance_id.as_deref(),
            Some(host_b.identity().instance_id.as_str())
        );

        // The Host switched away from keeps running its own process lifetime.
        assert!(host_status_ok(host_a.data_root()));

        let back = manager.switch(HostTarget::Embedded).unwrap();
        assert_eq!(back.state.mode, HostConnectionMode::Embedded);
        assert_eq!(back.state.generation, 4);
        assert_eq!(
            back.state.data_root.as_deref(),
            Some(embedded_root.to_string_lossy().as_ref())
        );

        manager.shutdown();
        host_a.shutdown();
        host_b.shutdown();
        cleanup(&[
            embedded_root,
            host_a.data_root().to_path_buf(),
            host_b.data_root().to_path_buf(),
            manager.registry.root().to_path_buf(),
        ]);
    }

    #[test]
    fn failed_preparation_and_activation_keep_the_current_host_and_events() {
        let (manager, outlet) = test_manager("failed");
        let before = manager.state();
        assert_eq!(before.mode, HostConnectionMode::Embedded);

        let error = manager
            .switch(HostTarget::Registration {
                instance_id: "missing-instance".into(),
            })
            .unwrap_err();

        assert!(error.contains("missing-instance"));
        let after = manager.state();
        assert_eq!(after.mode, before.mode);
        assert_eq!(after.instance_id, before.instance_id);
        assert_eq!(after.generation, before.generation);

        let host = standalone_host("failed-activation");
        let generation = manager.allocate_generation();
        let prepared = manager
            .prepare_attached_data_root(host.data_root(), generation)
            .unwrap();
        *prepared.reader_error.as_ref().unwrap().lock().unwrap() = Some("reader closed".into());
        let error = match manager.install_prepared(prepared) {
            Err(error) => error,
            Ok(_) => panic!("a failed reader must not become active"),
        };
        assert!(error.contains("reader closed"));
        assert_eq!(manager.state().instance_id, before.instance_id);
        assert_eq!(manager.state().generation, before.generation);
        assert!(host_status_ok(host.data_root()));
        manager.dispatch(add_track("Still active")).unwrap();
        manager.router.receive(
            before.generation,
            HostEventFrame::new("transport-status", json!({"position":"active"})),
        );
        manager.router.receive(
            generation,
            HostEventFrame::new("transport-status", json!({"position":"discarded"})),
        );
        let events = outlet.events();
        let positions = events
            .iter()
            .filter_map(|event| match event {
                RecordedEvent::Frame { payload } => payload["position"].as_str(),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(positions, ["active"]);
        host.shutdown();
        cleanup(&[host.data_root().to_path_buf()]);

        manager.shutdown();
        cleanup(&[
            manager.settings.data_root.clone(),
            manager.registry.root().to_path_buf(),
        ]);
    }

    #[test]
    fn a_failed_host_info_request_does_not_hide_other_hosts() {
        let (manager, _outlet) = test_manager("partial-list");
        let host_a = standalone_host("partial-list-a");
        register_host(&manager, &host_a);

        let fake_instance_id = new_instance_id();
        let fake_descriptor = EndpointDescriptor::new(fake_instance_id.clone(), std::process::id());
        let fake_server = info_failing_host_server(fake_descriptor.clone());
        let fake_root = temp_root("partial-list-b");
        manager
            .registry
            .register(&LocalHostRegistration::from_descriptor(
                &fake_root,
                &fake_descriptor,
                now_ms().saturating_add(1),
            ))
            .expect("the failing Host should be registered");

        let hosts = manager
            .list_local_hosts()
            .expect("one Host info failure should not fail discovery");

        assert_eq!(hosts.len(), 1);
        assert_eq!(hosts[0].instance_id, host_a.identity().instance_id);

        fake_server
            .join()
            .expect("the fake Host server should stop");
        manager.shutdown();
        host_a.shutdown();
        cleanup(&[
            manager.settings.data_root.clone(),
            host_a.data_root().to_path_buf(),
            fake_root,
            manager.registry.root().to_path_buf(),
        ]);
    }

    #[test]
    fn stale_generation_events_never_reach_the_frontend() {
        let (manager, outlet) = test_manager("stale-events");
        let host = standalone_host("stale-events-host");
        register_host(&manager, &host);

        let switched = manager
            .switch(HostTarget::Registration {
                instance_id: host.identity().instance_id.clone(),
            })
            .unwrap();
        let active_generation = switched.state.generation;

        manager.router.receive(
            active_generation - 1,
            HostEventFrame::new("transport-status", json!({ "position": "stale" })),
        );
        manager.router.receive(
            active_generation + 1,
            HostEventFrame::new("transport-status", json!({ "position": "future" })),
        );
        manager.router.receive(
            active_generation,
            HostEventFrame::new("transport-status", json!({ "position": "current" })),
        );

        let recorded = outlet.events();
        let positions: Vec<&str> = recorded
            .iter()
            .filter_map(|event| match event {
                RecordedEvent::Frame { payload } => payload["position"].as_str(),
                _ => None,
            })
            .collect();
        assert_eq!(positions, vec!["current"]);

        manager.shutdown();
        host.shutdown();
        cleanup(&[
            manager.settings.data_root.clone(),
            host.data_root().to_path_buf(),
            manager.registry.root().to_path_buf(),
        ]);
    }

    #[test]
    fn external_project_activation_rebinds_desktop_commands_to_the_new_project() {
        // Arrange
        let (manager, _outlet) = test_manager("external-activation");
        let root = manager.settings.data_root.clone();
        let generation = manager.state().generation;
        let initial_project_id = manager.router.active_project().unwrap();
        let external = LocalHostClient::connect_data_root(&root).unwrap();

        // Act: another client of the embedded Host switches the Project.
        let created = external
            .request(
                &ControlRequest::new(
                    "external-project-create",
                    RequestOrigin::Agent,
                    "project.create",
                    json!({"name": "From CLI"}),
                )
                .with_expected_project_id(initial_project_id.clone()),
            )
            .unwrap();
        assert!(created.ok, "{:?}", created.error);
        let active_project_id = manager.router.active_project().unwrap();

        // Assert
        assert_ne!(active_project_id, initial_project_id);
        manager
            .dispatch(add_track("After external switch"))
            .unwrap();

        // A Host this Desktop already left cannot rebind later commands.
        manager.router.receive(
            generation - 1,
            HostEventFrame::new(
                "project-activated",
                json!({"projectState": {"activeProjectId": initial_project_id}}),
            ),
        );
        assert_eq!(manager.router.active_project().unwrap(), active_project_id);

        manager.shutdown();
        cleanup(&[root, manager.registry.root().to_path_buf()]);
    }

    #[test]
    fn a_lower_target_sequence_is_adopted_after_a_switch() {
        let (manager, _outlet) = test_manager("sequence");
        manager
            .dispatch(add_track("Raises the embedded sequence"))
            .unwrap();
        manager
            .dispatch(add_track("Raises the embedded sequence"))
            .unwrap();
        let embedded_sequence = manager.desktop_bootstrap().unwrap().canonical.sequence;
        assert_eq!(embedded_sequence, 2);
        let host = standalone_host("sequence-host");
        register_host(&manager, &host);

        let switched = manager
            .switch(HostTarget::Registration {
                instance_id: host.identity().instance_id.clone(),
            })
            .unwrap();

        assert_eq!(switched.state.mode, HostConnectionMode::Attached);
        assert!(switched.bootstrap.canonical.sequence < embedded_sequence);
        let response = LocalHostClient::connect_data_root(host.data_root())
            .unwrap()
            .request(
                &add_track("After the switch")
                    .into_request("lower-sequence-mutation", RequestOrigin::Person)
                    .with_expected_project_id(switched.bootstrap.project_state.active_project_id),
            )
            .unwrap();
        assert!(response.ok);
        assert_eq!(
            response.sequence,
            Some(switched.bootstrap.canonical.sequence + 1)
        );

        manager.shutdown();
        host.shutdown();
        cleanup(&[
            manager.settings.data_root.clone(),
            host.data_root().to_path_buf(),
            manager.registry.root().to_path_buf(),
        ]);
    }

    #[test]
    fn an_external_host_death_moves_the_desktop_to_disconnected() {
        let (manager, outlet) = test_manager("disconnect");
        let host = standalone_host("disconnect-host");
        register_host(&manager, &host);
        manager
            .switch(HostTarget::Registration {
                instance_id: host.identity().instance_id.clone(),
            })
            .unwrap();

        host.shutdown();

        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let state = manager.state();
            let invalidated = outlet.events().iter().any(|event| {
                matches!(
                    event,
                    RecordedEvent::Invalidated { generation } if *generation == state.generation
                )
            });
            if state.mode == HostConnectionMode::Disconnected && invalidated {
                assert_eq!(
                    state.instance_id.as_deref(),
                    Some(host.identity().instance_id.as_str())
                );
                assert_eq!(
                    state.data_root.as_deref(),
                    Some(host.data_root().to_string_lossy().as_ref())
                );
                assert!(state.reason.is_some());
                break;
            }
            assert!(
                Instant::now() < deadline,
                "the Desktop did not observe the Host death in time"
            );
            thread::sleep(Duration::from_millis(50));
        }

        manager.shutdown();
        cleanup(&[
            manager.settings.data_root.clone(),
            host.data_root().to_path_buf(),
            manager.registry.root().to_path_buf(),
        ]);
    }

    #[test]
    fn an_attached_desktop_shutdown_keeps_the_external_host_alive() {
        let (manager, _outlet) = test_manager("attached-exit");
        let host = standalone_host("attached-exit-host");
        register_host(&manager, &host);
        manager
            .switch(HostTarget::Registration {
                instance_id: host.identity().instance_id.clone(),
            })
            .unwrap();

        manager.shutdown();

        assert_eq!(manager.state().mode, HostConnectionMode::Disconnected);
        assert!(host_status_ok(host.data_root()));
        host.shutdown();
        cleanup(&[
            manager.settings.data_root.clone(),
            host.data_root().to_path_buf(),
            manager.registry.root().to_path_buf(),
        ]);
    }

    #[test]
    fn an_embedded_desktop_shutdown_stops_the_embedded_host_orderly() {
        let (manager, _outlet) = test_manager("embedded-exit");
        let root = manager.settings.data_root.clone();

        manager.shutdown();

        assert_eq!(manager.state().mode, HostConnectionMode::Disconnected);
        assert!(!riffra_control::endpoint_path(&root).exists());
        // The Data Root lease is released, so another Host can open the root.
        let reopened = DawHost::open(
            HostConfig {
                data_root: root.clone(),
                showcase_resources_root: root.clone(),
                built_in_instruments_root: root.clone(),
                safe_mode: true,
                binaries: offline_binaries(&root),
            },
            Arc::new(NoopHostEventSink),
        )
        .expect("the embedded Data Root should be reusable after shutdown");
        reopened.shutdown();
        cleanup(&[root, manager.registry.root().to_path_buf()]);
    }

    #[test]
    fn an_active_recording_rejects_the_switch() {
        assert_eq!(
            ensure_no_active_recording(true).unwrap_err(),
            "Stop recording before switching Hosts."
        );
        assert!(ensure_no_active_recording(false).is_ok());
    }

    #[test]
    fn an_idle_embedded_host_passes_the_recording_check() {
        let (manager, _outlet) = test_manager("idle-recording");

        assert!(!manager.current_recording_active().unwrap());

        manager.shutdown();
        cleanup(&[
            manager.settings.data_root.clone(),
            manager.registry.root().to_path_buf(),
        ]);
    }
}
