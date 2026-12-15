//! Score document results.

use crate::score_yaml::locate::{ScoreLocation, ScorePosition};

use riffra_core::{
    CanonicalState, Change, ChangeGroup, CreativeSession, DeviceId, RevisionMeta, TrackId,
};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// One structured diagnostic produced while reading a Score document.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ScoreDiagnostic {
    pub severity: ScoreDiagnosticSeverity,
    /// Score field path owning the problem.
    pub path: String,
    /// Human-readable description of the problem.
    pub message: String,
    /// One-based line of the problem, or zero when the source has no position.
    pub line: usize,
    /// One-based column of the problem, or zero when the source has no position.
    pub column: usize,
    /// Additional source metadata for the diagnostic.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "unknown")]
    pub detail: Option<serde_json::Value>,
}

/// Severity of a Score diagnostic.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum ScoreDiagnosticSeverity {
    Error,
    Warning,
}

/// Counts of the musical content a Score document expands to.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ScoreSummary {
    pub title: String,
    pub ticks_per_beat: u16,
    pub length_ticks: u64,
    pub section_count: usize,
    pub instrument_count: usize,
    pub lane_count: usize,
    pub note_count: usize,
    pub control_count: usize,
}

/// Result of validating a Score document without creating a Project.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ScoreValidation {
    /// Whether the document could be resolved and expanded completely.
    pub valid: bool,
    /// Problems and warnings in source order.
    pub diagnostics: Vec<ScoreDiagnostic>,
    /// Expansion counts when the document is valid.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub summary: Option<ScoreSummary>,
}

/// One expanded Score section occurrence.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ScoreSectionInspection {
    pub name: String,
    pub bars: usize,
    pub tonic: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub scale: Option<String>,
    pub bpm: f64,
    pub meter: String,
    pub start_tick: u64,
    pub end_tick: u64,
    pub chords: Vec<ScoreChordInspection>,
}

/// One resolved chord change in a Score section occurrence.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ScoreChordInspection {
    pub tick: u64,
    pub chord: String,
}

/// One expanded Score lane and its resolved instruments.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ScoreLaneInspection {
    pub id: String,
    pub gain_db: f64,
    pub notes: usize,
    pub controls: usize,
    /// Expanded events in timeline order with their Score source locations;
    /// empty unless the command requests them.
    #[ts(type = "unknown[]")]
    pub events: Vec<serde_json::Value>,
}

/// One Score instrument and the source it resolves to.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ScoreInstrumentInspection {
    pub id: String,
    pub name: String,
    pub kind: ScoreInstrumentKind,
    /// Absolute definition path for a Sonalloy source.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub definition: Option<String>,
    /// Whether the definition is a bundled preset.
    pub built_in: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub plugin_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub plugin_identifier: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub plugin_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub kit: Option<String>,
}

/// Execution source used by a Score instrument.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum ScoreInstrumentKind {
    Builtin,
    Vst3,
    Audio,
    KitMember,
}

/// One Score-defined mixing bus.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ScoreBusInspection {
    pub id: String,
    pub kind: String,
    pub gain_db: f64,
    pub pan: f64,
}

/// One parallel send in the Score mix.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ScoreSendInspection {
    pub from: String,
    pub bus: String,
    pub level_db: f64,
    pub position: String,
    pub enabled: bool,
}

/// One sidechain route in the Score mix.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ScoreSidechainInspection {
    pub from: String,
    pub owner_kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub owner_id: Option<String>,
    pub effect: String,
    pub level_db: f64,
    pub position: String,
    pub enabled: bool,
}

/// One audio clip specification and its expanded musical positions.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ScoreAudioClipInspection {
    pub id: String,
    pub section: String,
    pub instrument: String,
    pub file: String,
    pub start_ticks: Vec<u64>,
    pub offset_seconds: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub duration_seconds: Option<f64>,
    pub gain_db: f64,
    pub pan: f64,
    pub fade_in_seconds: f64,
    pub fade_out_seconds: f64,
}

/// One Track generated from a Score instrument, kit, or audio declaration.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ScoreTrackInspection {
    /// Logical Score instrument or kit id.
    pub id: String,
    /// `instrument`, `kit`, or `audio`.
    pub kind: String,
    pub track_id: TrackId,
    pub name: String,
    pub gain_db: f64,
    pub pan: f64,
    /// Score bus id, or `None` for the master output.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub output: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub device_id: Option<DeviceId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub plugin_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub plugin_identifier: Option<String>,
    pub effect_ids: Vec<String>,
    pub note_count: usize,
}

/// One Kit Track aggregated from member trigger notes.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ScoreKitInspection {
    pub id: String,
    pub track_id: TrackId,
    pub device_id: DeviceId,
    pub plugin_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub plugin_identifier: Option<String>,
    pub members: Vec<String>,
    pub effect_ids: Vec<String>,
    pub note_count: usize,
}

/// One effect device generated from a Score effect chain.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ScoreEffectInspection {
    /// `instrument`, `kit`, `audio`, `bus`, or `master`.
    pub owner_kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub owner_id: Option<String>,
    /// Score effect id inside its owner chain.
    pub id: String,
    pub plugin_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub plugin_identifier: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub plugin_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub native_effect_type: Option<riffra_core::InternalEffectType>,
    pub bypassed: bool,
}

/// One automation lane generated from the Score mix.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ScoreAutomationInspection {
    pub target: String,
    pub interpolation: String,
    pub points: usize,
}

/// Detailed structure expanded from one Score document.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ScoreInspection {
    pub tracks: Vec<ScoreTrackInspection>,
    pub kits: Vec<ScoreKitInspection>,
    pub effects: Vec<ScoreEffectInspection>,
    pub automation: Vec<ScoreAutomationInspection>,
    pub summary: ScoreSummary,
    pub sections: Vec<ScoreSectionInspection>,
    pub instruments: Vec<ScoreInstrumentInspection>,
    pub lanes: Vec<ScoreLaneInspection>,
    /// Logical VST3 key switch and CC controls with their Score source locations;
    /// empty unless the command requests events.
    #[ts(type = "unknown[]")]
    pub performance_controls: Vec<serde_json::Value>,
    pub diagnostics: Vec<ScoreDiagnostic>,
    pub buses: Vec<ScoreBusInspection>,
    pub sends: Vec<ScoreSendInspection>,
    pub sidechains: Vec<ScoreSidechainInspection>,
    pub audio_clips: Vec<ScoreAudioClipInspection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub master_gain_db: Option<f64>,
}

/// Result of synchronizing the active Project with its linked Score file.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ScoreRebuild {
    pub project_id: String,
    /// Whether the Score-owned performance changed.
    pub changed: bool,
    /// Whether the stored Score body changed.
    pub yaml_changed: bool,
    /// Whether the linked file path or external instrument bindings changed.
    pub link_changed: bool,
    /// Canonical sequence after the synchronization.
    pub sequence: u64,
    /// Linked Score file when the Project has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub path: Option<String>,
    /// Diagnostics reported while accepting the Score.
    pub diagnostics: Vec<ScoreDiagnostic>,
    /// Changes between the unreflected head and the rebuilt revision.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub residual: Option<HistoryDiff>,
}

/// Result of writing the head revision's Score body back to the linked file.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ScoreRestore {
    /// Absolute path of the written Score file.
    pub path: String,
    /// Revision that became the score base.
    pub revision: riffra_core::RevisionNumber,
}

/// Result of writing a plugin state into the linked song folder.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ScoreFileWritten {
    /// The path to write in the Score, relative to the song folder.
    pub path: String,
}

/// Result of writing an audio clip into the linked song folder.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ScoreAudioWritten {
    /// The path to write in the Score, relative to the song folder.
    pub path: String,
    /// Placement of the clip in the Score form; absent outside the form.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub at: Option<ScorePosition>,
    pub offset_seconds: f64,
    pub duration_seconds: f64,
    pub gain_db: f64,
    pub fade_in_seconds: f64,
    pub fade_out_seconds: f64,
}

/// Whether the active Project is synchronized with its linked Score file.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum ScoreSyncState {
    /// The active Project has no linked Score file.
    #[default]
    Unlinked,
    /// The stored Score matches the linked file.
    Synced,
    /// The Project holds changes the Score file does not have yet.
    Unreflected,
    /// The Score file changed while the Project holds changes the file does not
    /// have, so the file is not applied.
    Held,
    /// A changed Score file is being read and applied.
    Reading,
    /// The linked file could not be read or applied.
    Failed,
}

/// Synchronization state of the active Project's linked Score file.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ScoreSyncStatus {
    pub state: ScoreSyncState,
    /// Project whose Score is synchronized.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub project_id: Option<String>,
    /// Absolute path of the linked Score file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub path: Option<String>,
    /// Canonical sequence at the last successful acceptance.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub sequence: Option<u64>,
    /// Session update timestamp at the last successful acceptance.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub updated_at_ms: Option<u64>,
    /// Diagnostics of the latest failed synchronization.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub diagnostics: Vec<ScoreDiagnostic>,
}

/// One part of a Session that the exported Score cannot express.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ScoreExportOmission {
    /// Session object that was not exported, such as `track "Lead" / clip "Verse"`.
    pub subject: String,
    /// Why the Score cannot express it.
    pub message: String,
}

/// Result of writing the active Project as a Score song folder.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ScoreExport {
    /// Absolute path of the written `score.yaml`.
    pub path: String,
    /// Session content the Score cannot express.
    pub omissions: Vec<ScoreExportOmission>,
    /// Synchronization result when linking was requested.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub link: Option<ScoreRebuild>,
}

/// Summary of one Score YAML specification topic.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ScoreSpecTopicSummary {
    pub topic: String,
    pub title: String,
    pub summary: String,
}

/// Score YAML language specification slice for one topic.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ScoreSpec {
    pub topic: String,
    pub available_topics: Vec<ScoreSpecTopicSummary>,
    pub content: String,
}

/// The changes between two revisions, as `history.diff` returns them.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct HistoryDiff {
    /// Revision compared from.
    pub from: RevisionMeta,
    /// Revision compared to.
    pub to: RevisionMeta,
    /// PPQ of every tick in this diff; it is the PPQ of the `to` revision.
    pub ppq: u32,
    /// Every change, with where it was written in the Score.
    pub changes: Vec<LocatedChange>,
    /// The changes arranged into the rows a list shows.
    pub groups: Vec<ChangeGroup>,
}

impl HistoryDiff {
    /// Compares two revisions of one Project and places every change in the
    /// Score of the `to` revision.
    pub fn between(
        from: RevisionMeta,
        from_session: &CreativeSession,
        to: RevisionMeta,
        to_session: &CreativeSession,
    ) -> Result<Self, String> {
        let diff =
            riffra_core::diff_songs(from_session, to_session).map_err(|error| error.to_string())?;
        let changes = crate::score_yaml::locate::locate_changes(
            from_session,
            from.origin,
            to_session,
            &diff,
        )?
        .into_iter()
        .zip(diff.changes)
        .map(|((position, location), change)| LocatedChange {
            change,
            position,
            location,
        })
        .collect();
        Ok(Self {
            from,
            to,
            ppq: diff.ppq,
            changes,
            groups: diff.groups,
        })
    }

    /// Compares a Score rebuild of `previous` with the revision it produced,
    /// when `previous` held changes the Score file did not have.
    pub fn residual(
        previous: &CanonicalState,
        rebuilt: &CanonicalState,
    ) -> Result<Option<Self>, String> {
        if !previous.history.unreflected {
            return Ok(None);
        }
        Self::between(
            previous.history.head.clone(),
            &previous.session,
            rebuilt.history.head.clone(),
            &rebuilt.session,
        )
        .map(Some)
    }
}

/// One change of `history.diff`, placed in the Score.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
pub struct LocatedChange {
    /// What changed and in which range.
    #[serde(flatten)]
    pub change: Change,
    /// Position of the change in the Score form of the `to` revision.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub position: Option<ScorePosition>,
    /// Token of the `from` revision's Score body that wrote the removed or
    /// modified note.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub location: Option<ScoreLocation>,
}
