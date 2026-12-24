//! Params of Project container commands.

use super::runtime::RenderRange;
use super::score::ScoreSpecTopic;
use riffra_core::TrackId;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use ts_rs::TS;

#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[ts(optional_fields = nullable)]
pub struct ProjectCreateParams {
    pub name: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ProjectOpenParams {
    pub project_id: String,
}

/// Permanently deletes a Project that is not the active Project.
#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ProjectDeleteParams {
    pub project_id: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ProjectRenameParams {
    pub name: String,
}

/// Imports a `.riffra` package manifest as a new Project.
#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ProjectImportParams {
    pub path: PathBuf,
}

/// Reads a Score YAML file without changing any Project.
#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ScoreDocumentParams {
    /// Score YAML file.
    pub path: PathBuf,
    /// Sonalloy definition JSON for each `external: true` instrument ID.
    #[serde(default)]
    pub bindings: std::collections::BTreeMap<String, PathBuf>,
}

/// Expands a Score YAML file into its resolved structure.
#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ScoreInspectParams {
    /// Score YAML file.
    pub path: PathBuf,
    /// Sonalloy definition JSON for each `external: true` instrument ID.
    #[serde(default)]
    pub bindings: std::collections::BTreeMap<String, PathBuf>,
    /// Include every expanded event; the default reports only counts per lane.
    #[serde(default)]
    pub events: bool,
}

/// Returns the Score YAML language specification by topic.
#[derive(Clone, Debug, Default, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[ts(optional_fields = nullable)]
pub struct ScoreSpecParams {
    /// Topic to read; omit (or pass `overview`) for a minimal template and topic index.
    pub topic: Option<ScoreSpecTopic>,
}

/// Synchronizes the active Project with its linked Score YAML file.
#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[ts(optional_fields = nullable)]
pub struct ProjectRebuildScoreParams {
    /// Score YAML file; omit to read the Project's linked file.
    pub path: Option<PathBuf>,
    /// External instrument binding added or replaced as ID=DEFINITION.
    #[serde(default)]
    pub bindings: std::collections::BTreeMap<String, PathBuf>,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ProjectExportParams {
    pub output: PathBuf,
}

/// Writes the active Project as a Score song folder.
#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ProjectExportScoreParams {
    /// Song folder to create; it must not exist.
    pub path: PathBuf,
    /// Links the Project to the exported Score.
    #[serde(default)]
    pub link: bool,
}

/// Writes the active Project's visual snapshot and the renderer that draws it.
#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ProjectExportVisualParams {
    /// Folder to create; it must not exist.
    pub path: PathBuf,
}

/// Writes what one built-in Instrument plays as a Sonalloy event sequence.
#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[ts(optional_fields = nullable)]
pub struct ProjectExportEventsParams {
    /// JSON file to create; it must not exist.
    pub path: PathBuf,
    pub track_id: TrackId,
    #[serde(default)]
    pub range: RenderRange,
    /// Frame rate the event positions use; defaults to 48000.
    pub sample_rate: Option<u32>,
}
