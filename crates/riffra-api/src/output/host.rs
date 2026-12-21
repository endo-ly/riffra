//! Host identity and bootstrap results.

use super::ClientCanonicalState;
use super::{AudioState, AudioStatus, PluginEntry, ProjectState, RuntimeProjectionStatus};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use ts_rs::TS;

/// Host-owned state required to initialize an attached Desktop.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct HostBootstrap {
    pub canonical: ClientCanonicalState,
    pub project_state: ProjectState,
    pub plugin_catalog: Vec<PluginEntry>,
    pub runtime_started: bool,
    pub runtime_startup_finished: bool,
    pub runtime_projection: RuntimeProjectionStatus,
    pub audio_status: AudioStatus,
    /// Whether the active Project opened an older revision because the newest could not be read.
    pub recovered: bool,
    pub safe_mode: bool,
    pub data_root: PathBuf,
    /// Current synchronization state of the linked Score file.
    pub score_sync: super::ScoreSyncStatus,
}

/// Identity and health of the Host answering `host.status`.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct HostStatus {
    pub instance_id: String,
    pub pid: u32,
    pub safe_mode: bool,
    pub data_root: String,
    pub runtime_generation: u64,
    /// Whether a render job would be lost if the Host stopped now.
    pub rendering: bool,
    /// Whether a recording is being captured or finalized.
    pub recording: bool,
}

/// Lightweight Host description used by Host selectors.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct HostInfo {
    pub instance_id: String,
    pub pid: u32,
    pub data_root: String,
    pub project_name: Option<String>,
    pub safe_mode: bool,
    pub runtime_state: AudioState,
}
