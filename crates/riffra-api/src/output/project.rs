//! Project container results.

use super::ClientCanonicalState;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Summary of one Project container exposed to Desktop and CLI clients.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProjectSummary {
    pub project_id: String,
    pub name: String,
    pub updated_at_ms: u64,
    pub error: Option<String>,
}

/// Project selection state shared by Desktop and CLI clients.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProjectState {
    pub active_project_id: String,
    pub projects: Vec<ProjectSummary>,
}

/// Atomic result of changing the active Project.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProjectActivationResult {
    pub project_state: ProjectState,
    pub canonical: ClientCanonicalState,
    /// Whether the newest history could not be read and an older revision was opened.
    pub recovered: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProjectExport {
    pub path: String,
    pub session_id: String,
    pub exported_at_ms: u64,
    pub asset_count: usize,
}

/// Result of exporting MIDI to a file.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct MidiExport {
    pub path: String,
    pub note_count: usize,
}

/// Result of exporting one Instrument Track's events.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct EventsExport {
    pub path: String,
    /// Definition the Track plays, ready for `sonalloy render events`.
    pub definition_path: String,
    pub sample_rate: u32,
    pub duration_frames: u64,
    /// Constant tempo to pass as `--tempo`: the tempo at the range start.
    pub tempo_bpm: f64,
    pub note_count: usize,
    pub warnings: Vec<String>,
}
