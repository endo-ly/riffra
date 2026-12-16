//! Visual snapshot contract.

use riffra_core::TrackId;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Result of exporting a visual snapshot and its renderer.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct VisualExport {
    /// Folder the visual export was written to.
    pub path: String,
}

/// A time-expanded view of the active Project that a renderer draws.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct VisualSnapshot {
    pub schema_version: u32,
    pub title: String,
    pub duration_sec: f64,
    pub tempos: Vec<VisualTempo>,
    pub meters: Vec<VisualMeter>,
    pub beats: Vec<VisualBeat>,
    pub sections: Vec<VisualSection>,
    pub chords: Vec<VisualChord>,
    pub tracks: Vec<VisualTrack>,
    pub drum_lanes: Vec<VisualDrumLane>,
}

/// A tempo change and its time from the start of the song.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct VisualTempo {
    pub t: f64,
    pub bpm: f64,
}

/// A time-signature change and the bar it starts.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct VisualMeter {
    pub t: f64,
    pub bar: u32,
    pub numerator: u8,
    pub denominator: u8,
}

/// One beat of the arrangement.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct VisualBeat {
    pub t: f64,
    pub bar: u32,
    pub beat: u32,
    pub downbeat: bool,
}

/// One region of the arrangement and its key.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct VisualSection {
    pub name: String,
    pub occurrence: u32,
    pub start_sec: f64,
    pub end_sec: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub key: Option<VisualKey>,
    #[serde(skip)]
    #[ts(skip)]
    pub start_tick: u64,
    #[serde(skip)]
    #[ts(skip)]
    pub end_tick: u64,
}

/// The key one section is written in, resolved to pitch classes.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct VisualKey {
    pub tonic: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub scale: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub tonic_pc: Option<u8>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scale_pcs: Vec<u8>,
}

/// One playable Track with its notes and sustain ranges.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct VisualTrack {
    pub id: TrackId,
    pub name: String,
    pub category: TrackCategory,
    pub notes: Vec<VisualNote>,
    pub sustain: Vec<VisualSustain>,
}

/// A sustain pedal range.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct VisualSustain {
    pub start_sec: f64,
    pub end_sec: f64,
}

/// One sounding note.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct VisualNote {
    pub start_sec: f64,
    pub end_sec: f64,
    pub midi: u8,
    pub velocity: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub chord_role: Option<ChordRole>,
    pub top: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub lyric: Option<String>,
    #[serde(skip)]
    #[ts(skip)]
    pub id: String,
    #[serde(skip)]
    #[ts(skip)]
    pub start_tick: u64,
    #[serde(skip)]
    #[ts(skip)]
    pub end_tick: u64,
    #[serde(skip)]
    #[ts(skip)]
    pub channel: u8,
    #[serde(skip)]
    #[ts(skip)]
    pub source_midi: u8,
}

/// One drum pitch of a Track.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct VisualDrumLane {
    pub track_id: TrackId,
    pub pitch: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub label: Option<String>,
    pub hits: Vec<VisualDrumHit>,
}

/// One drum hit on a lane.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct VisualDrumHit {
    pub t: f64,
    pub bar: u32,
    pub step: u64,
    pub velocity: u8,
    pub accent: bool,
}

/// How a Track is drawn without relying on its name.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum TrackCategory {
    Vocal,
    Lead,
    Chords,
    Arp,
    Bass,
    Drums,
}

/// A chord sounding over a non-overlapping range of the arrangement.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct VisualChord {
    pub start_sec: f64,
    pub end_sec: f64,
    pub symbol: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub degree: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub root_pc: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub bass_pc: Option<u8>,
    pub tones_pc: Vec<u8>,
    #[serde(skip)]
    #[ts(skip)]
    pub start_tick: u64,
    #[serde(skip)]
    #[ts(skip)]
    pub end_tick: u64,
}

/// The role a note plays in the chord sounding when it starts.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum ChordRole {
    Root,
    ChordTone,
    Tension,
    NonChord,
}

impl VisualChord {
    pub fn role(&self, pitch_class: u8) -> ChordRole {
        let sounding = self.tones_pc.contains(&pitch_class);
        let Some(root_pc) = self.root_pc else {
            return if sounding {
                ChordRole::ChordTone
            } else {
                ChordRole::NonChord
            };
        };
        if pitch_class == root_pc {
            return ChordRole::Root;
        }
        if !sounding {
            return ChordRole::NonChord;
        }
        let interval = (12 + pitch_class - root_pc) % 12;
        let mut intervals_mask: u16 = 0;
        for &tone in &self.tones_pc {
            intervals_mask |= 1_u16 << ((12 + tone - root_pc) % 12);
        }
        let has = |semitones: u8| (intervals_mask & (1_u16 << semitones)) != 0;
        match interval {
            3 | 4 | 7 | 10 | 11 => ChordRole::ChordTone,
            6 | 8 if has(7) => ChordRole::Tension,
            6 | 8 => ChordRole::ChordTone,
            9 if has(10) || has(11) => ChordRole::Tension,
            9 => ChordRole::ChordTone,
            _ => ChordRole::Tension,
        }
    }
}
