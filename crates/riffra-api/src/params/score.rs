//! Parameters of Score document commands, owned by the Score interchange.

use riffra_core::{ClipId, DeviceId};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use ts_rs::TS;

/// Imports a Score YAML file as a new active Project.
#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ProjectImportScoreParams {
    /// Score YAML file.
    pub path: PathBuf,
    /// Sonalloy definition JSON for each `external: true` instrument ID.
    #[serde(default)]
    pub bindings: std::collections::BTreeMap<String, PathBuf>,
}

/// Topic of the Score YAML language specification to return.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ScoreSpecTopic {
    /// Minimal working template and topic index.
    Overview,
    /// Top-level structure, meta, form, and built-in scales.
    Structure,
    /// Degrees, octaves, relative_to, register, c-tokens, and tonic override.
    Pitch,
    /// Common time axis, pattern grammar, phrases (single notes and chords), drums, pedal, articulations, swing, and timing_offset_steps.
    Pattern,
    /// Chord notation, modifiers, bars of chords (equal split, explicit lengths, anticipation <).
    Chords,
    /// Phrase inheritance (from/replace/use/pickup_steps), section inheritance (from), and drum reuse (use/from/overrides).
    Materials,
    /// Parts, pedal, drums, audio_clips, time_changes, and partial bars.
    Sections,
    /// Instruments (built-in, VST3 source, kit, audio, effects) and kits.
    Instruments,
    /// Parameter IDs, ranges, and defaults of every native effect.
    Effects,
    /// All event kinds (hit/phrase/sustain/pitch_bend/mod_wheel/aftertouch/automation), control boundaries, and VST3 articulation/CC control.
    Events,
    /// Mix routing (tracks, buses, sends, sidechain, master), mix.automation, and mix.ducking.
    Mix,
    /// Syntax rules, identifier rules, diagnostics, unimplemented extensions, and field contracts.
    Diagnostics,
}

/// Writes the state of one device's plugin into the linked song folder.
#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ScoreWritePluginStateParams {
    /// Channel owning the device.
    pub owner: riffra_core::DeviceOwner,
    /// Device whose plugin state is written.
    pub device_id: DeviceId,
    /// Path relative to the song folder, such as `states/bass.json`.
    pub path: String,
}

/// Writes one audio clip's material into the linked song folder.
#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ScoreWriteAudioParams {
    /// Clip whose material is written.
    pub clip_id: ClipId,
    /// Path relative to the song folder, such as `audio/take-03.wav`.
    pub path: String,
}
