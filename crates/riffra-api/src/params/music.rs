//! Params of music-level Clip, Note, harmony, phrase, and region commands.

use riffra_core::application::{HarmonyEventInput, MusicalMidiNoteInput};
use riffra_core::{
    ClipId, MusicalDuration, MusicalNoteName, MusicalPitch, MusicalPosition, MusicalTimeDelta,
    PhrasePattern, PhrasePlacement, RhythmPattern, TrackId,
};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[ts(optional_fields = nullable)]
pub struct MusicalMidiClipCreateParams {
    pub track_id: TrackId,
    pub start: MusicalPosition,
    pub end: MusicalPosition,
    pub name: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[ts(optional_fields = nullable)]
pub struct MusicalMidiClipResizeParams {
    pub clip_id: ClipId,
    pub start: Option<MusicalPosition>,
    pub end: Option<MusicalPosition>,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct MusicalNoteInsertParams {
    pub clip_id: ClipId,
    pub notes: Vec<MusicalMidiNoteInput>,
    #[serde(default)]
    #[ts(as = "Option<bool>", optional)]
    pub clip_to_end: bool,
}

/// Selects Notes by Clip or Track and an optional half-open range.
#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[ts(optional_fields = nullable)]
pub struct MusicalNoteListParams {
    pub clip_id: Option<ClipId>,
    pub track_id: Option<TrackId>,
    pub start: Option<MusicalPosition>,
    pub end: Option<MusicalPosition>,
    #[serde(default)]
    pub include_ids: bool,
    /// Returns Clip-relative MIDI values instead of musical values.
    #[serde(default)]
    pub raw: bool,
}

/// Params of `music.note.update`; at least one note field is required.
#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[ts(optional_fields = nullable)]
pub struct MusicalNoteUpdateParams {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "riffra_core::application::deserialize_present_option"
    )]
    #[ts(optional, type = "string | null")]
    pub lyric: Option<Option<String>>,
    pub clip_id: ClipId,
    pub note_id: String,
    pub pitch: Option<MusicalPitch>,
    pub position: Option<MusicalPosition>,
    pub duration: Option<MusicalDuration>,
    pub velocity: Option<u8>,
    pub channel: Option<u8>,
}

/// Transforms the Notes selected by scope, range, pitch, and channel.
#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[ts(optional_fields = nullable)]
pub struct MusicalNoteTransformParams {
    pub clip_id: Option<ClipId>,
    pub track_id: Option<TrackId>,
    pub start: Option<MusicalPosition>,
    pub end: Option<MusicalPosition>,
    pub pitch: Option<MusicalPitch>,
    pub channel: Option<u8>,
    pub timing_offset: Option<MusicalTimeDelta>,
    pub velocity_offset: Option<i32>,
    pub transpose_semitones: Option<i16>,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct HarmonyResolveParams {
    pub chord: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct HarmonyInsertParams {
    pub events: Vec<HarmonyEventInput>,
}

/// Params of `music.harmony.update`.
///
/// A chord symbol and explicit tone fields are alternative complete chord
/// definitions; explicit fields are never inherited from the current chord.
#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[ts(optional_fields = nullable)]
pub struct HarmonyUpdateParams {
    pub event_id: String,
    pub start: Option<MusicalPosition>,
    pub end: Option<MusicalPosition>,
    pub chord: Option<String>,
    pub pitches: Option<Vec<MusicalNoteName>>,
    pub root: Option<MusicalNoteName>,
    pub bass: Option<MusicalNoteName>,
    pub label: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct HarmonyRemoveParams {
    pub event_ids: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[ts(optional_fields = nullable)]
pub struct HarmonyRealizeParams {
    pub clip_id: ClipId,
    pub start: Option<MusicalPosition>,
    pub end: Option<MusicalPosition>,
    /// Lowest octave of the voicing; defaults to 3.
    pub lowest_octave: Option<i8>,
    pub rhythm: Option<RhythmPattern>,
    pub velocity: Option<u8>,
    pub channel: Option<u8>,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[ts(optional_fields = nullable)]
pub struct PhraseInsertParams {
    pub clip_id: ClipId,
    pub pattern: PhrasePattern,
    pub placements: Vec<PhrasePlacement>,
    pub channel: Option<u8>,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[ts(optional_fields = nullable)]
pub struct PhrasePreviewParams {
    pub clip_id: ClipId,
    pub pattern: PhrasePattern,
    pub placements: Vec<PhrasePlacement>,
    pub channel: Option<u8>,
    #[serde(default)]
    pub include_notes: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RegionAddParams {
    pub name: String,
    pub start: MusicalPosition,
    pub end: MusicalPosition,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[ts(optional_fields = nullable)]
pub struct RegionUpdateParams {
    pub region_id: String,
    pub name: Option<String>,
    pub start: Option<MusicalPosition>,
    pub end: Option<MusicalPosition>,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RegionIdParams {
    pub region_id: String,
}

/// Selects a Clip or Track for Standard MIDI File export.
#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[ts(optional_fields = nullable)]
pub struct MidiExportParams {
    pub clip_id: Option<ClipId>,
    pub track_id: Option<TrackId>,
    pub output: std::path::PathBuf,
}
