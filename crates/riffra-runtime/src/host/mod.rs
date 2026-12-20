mod audio;
mod audition;
mod control;
mod lifecycle;
pub(crate) mod observations;
mod persistence;
mod plugin_scan;
mod project;
pub(crate) mod projection;
mod rig;
mod score_watch;
mod state;

pub(crate) use crate::events::HostEventHub;
pub(crate) use riffra_engine::{HostEvent, SharedHostEventSink};

pub(crate) use control::PublishOptions;

pub(crate) use state::HostState;

use crate::asset::application::{AssetPreviewContext, AssetPreviewOptions};
use crate::control::ControlServer;
use crate::dispatcher::HostDispatcher;
use crate::jobs::{self, JobRegistry};
use crate::recording::{self, RecordingContext};
use crate::render;
use crate::session::adapter::BYPASSED_DEVICE_MESSAGE;
use crate::session::{
    adapter as session_adapter,
    context::{self, SessionContext},
};
use crate::{analysis, library, missing};
use riffra_api::output::AudioStatus;
use riffra_api::output::{BackgroundJobStatus, JobKind};
use riffra_api::params::{AudioDriverConfig, RenderOptions};
use riffra_api::{ControlCommand, ControlOutput};
use riffra_catalog::plugins;
use riffra_control::{
    ControlRequest, ControlResponse, ErrorCode, HostIdentity, ProtocolError, RequestOrigin,
};
use riffra_core::CanonicalState;
use riffra_core::now_ms;
use riffra_engine::RuntimeBinaries;
use riffra_engine::audio::AudioSupervisor;
use riffra_engine::runtime::RuntimeError;
use riffra_engine::startup;
use riffra_engine::{
    AudioDeviceReopenOutcome, AudioPreferences, AudioPreferencesStore,
    active_device_matches_preferences, load_or_default,
};
use riffra_host::{DataRootLease, ProjectStore};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use thiserror::Error;

/// Composition configuration for one live Host.
#[derive(Clone, Debug)]
pub struct HostConfig {
    /// Data Root owned by the Host.
    pub data_root: PathBuf,
    /// Resource root containing the shipped built-in instrument presets.
    pub built_in_instruments_root: PathBuf,
    /// Resource root containing the shipped Showcase renderer and its font licenses.
    pub showcase_resources_root: PathBuf,
    /// Whether external audio, MIDI, and plugin processes remain offline.
    pub safe_mode: bool,
    /// Explicit native executable paths.
    pub binaries: RuntimeBinaries,
}

impl HostConfig {
    /// Creates a normal-mode configuration using executables beside `riffra`.
    pub fn new(
        data_root: PathBuf,
        built_in_instruments_root: PathBuf,
        showcase_resources_root: PathBuf,
    ) -> Result<Self, String> {
        Ok(Self {
            data_root,
            built_in_instruments_root,
            showcase_resources_root,
            safe_mode: false,
            binaries: RuntimeBinaries::beside_current_executable()?,
        })
    }
}

/// Errors raised while opening or shutting down a Host.
#[derive(Debug, Error)]
pub enum HostError {
    #[error("data root is already owned by another Riffra Host")]
    DataRootInUse,
    #[error("data root could not be opened: {0}")]
    DataRoot(String),
    #[error("session could not be loaded: {0}")]
    Session(String),
    #[error("control server could not start: {0}")]
    Control(String),
    #[error("host state could not be read: {0}")]
    State(String),
}

/// One live canonical Host and its shared runtime services.
pub struct DawHost {
    state: Arc<HostState>,
    identity: HostIdentity,
    control: Mutex<Option<ControlServer>>,
    startup: Mutex<Option<std::thread::JoinHandle<()>>>,
    plugin_persistence: Mutex<Option<persistence::PluginStatePersistenceCoordinator>>,
    score_watch: Mutex<Option<Box<score_watch::ScoreWatcher>>>,
    _runtime_state: riffra_host::runtime_state::RuntimeStateGuard,
}

impl DawHost {
    /// Returns the current canonical state without opening the Data Root.
    pub fn canonical_state(&self) -> Result<CanonicalState, HostError> {
        self.state.canonical()
    }

    /// Returns the Host-owned bootstrap snapshot used by Desktop shells.
    pub fn bootstrap(&self) -> Result<riffra_api::output::HostBootstrap, HostError> {
        self.state.bootstrap()
    }

    /// Dispatches one shared Control request through the in-process Host.
    pub fn dispatch_control(&self, request: ControlRequest) -> ControlResponse {
        self.state.dispatch_request(request)
    }

    /// Executes one already decoded command through the in-process Host,
    /// returning its typed output and canonical revision.
    ///
    /// # Errors
    /// Returns the same protocol error a request failure would carry.
    pub fn dispatch_command(
        &self,
        command: ControlCommand,
        origin: RequestOrigin,
        expected_project_id: Option<&str>,
    ) -> Result<(ControlOutput, u64), ProtocolError> {
        self.state
            .dispatch_command(command, origin, expected_project_id)
    }

    /// Returns the identity allocated for this Host process.
    pub fn identity(&self) -> &HostIdentity {
        &self.identity
    }

    /// Returns whether a connected client requested graceful process shutdown.
    pub fn shutdown_requested(&self) -> bool {
        self.state.shutdown_requested.load(Ordering::Acquire)
    }

    /// Reports whether the native audio engine is currently capturing input.
    pub fn recording_active(&self) -> bool {
        self.state
            .audio
            .query()
            .status()
            .map(|status| status.recording.active || status.recording.processing)
            .unwrap_or(false)
    }

    /// Returns the Data Root owned by the Host.
    pub fn data_root(&self) -> &std::path::Path {
        &self.state.data_root
    }
}
