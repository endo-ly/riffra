use crate::domain::ids::TrackId;
use crate::domain::instrument::{self, TrackInstrument};
use crate::domain::plugin::{self, EffectDevice};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// The production source hosted by a timeline track.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum TrackKind {
    Audio,
    Instrument,
}

/// A physical input channel routed to one Audio Track.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct AudioInputRoute {
    pub channel_index: u32,
}

/// A MIDI source and channel filter routed to one Instrument Track.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct MidiInputRoute {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub device_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub channel: Option<u8>,
}

/// A timeline track.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Track {
    pub id: TrackId,
    pub name: String,
    pub kind: TrackKind,
    pub gain_db: f64,
    pub pan: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub instrument: Option<TrackInstrument>,
    pub effects: Vec<EffectDevice>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub output_bus_id: Option<String>,
    #[serde(default)]
    pub pan_law: PanLaw,
    #[serde(default)]
    pub external_audio_source_track_ids: Vec<TrackId>,
    /// Score instrument that owns this Track when the Project is linked to a Score.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub score_instrument: Option<String>,
}

/// A partial update for a timeline Track.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackPatch {
    pub pan_law: Option<PanLaw>,
    pub external_audio_source_track_ids: Option<Vec<TrackId>>,
    pub name: Option<String>,
    pub gain_db: Option<f64>,
    pub pan: Option<f64>,
    pub muted: Option<bool>,
    pub solo: Option<bool>,
    pub armed: Option<bool>,
    pub monitoring: Option<MonitoringState>,
    /// Sets the presentation color; an empty string clears it and returns
    /// the track to automatic coloring.
    pub color: Option<String>,
}

/// Audio Track input monitoring state. `Auto` monitors only while the track is
/// armed; `On` always monitors; `Off` never monitors.
#[derive(
    Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, TS, schemars::JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum MonitoringState {
    #[default]
    Off,
    Auto,
    On,
}

impl Track {
    /// Creates a neutral audio track.
    pub fn audio(id: TrackId, name: String) -> Self {
        Self {
            pan_law: PanLaw::default(),
            external_audio_source_track_ids: Vec::new(),
            id,
            name,
            kind: TrackKind::Audio,
            gain_db: 0.0,
            pan: 0.0,
            instrument: None,
            effects: Vec::new(),
            output_bus_id: None,
            score_instrument: None,
        }
    }

    /// Creates a neutral Instrument Track with no assigned instrument.
    pub fn instrument(id: TrackId, name: String) -> Self {
        Self {
            kind: TrackKind::Instrument,
            ..Self::audio(id, name)
        }
    }

    /// Validates and normalizes the rules owned by one timeline track.
    pub(crate) fn validate_and_normalize(&mut self) -> Result<(), String> {
        if self.name.trim().is_empty() || self.id.as_str().trim().is_empty() {
            return Err("Tracks require non-empty ids and names.".into());
        }
        self.id.validate().map_err(|error| error.to_string())?;
        if self
            .score_instrument
            .as_deref()
            .is_some_and(|instrument| instrument.trim().is_empty())
        {
            return Err("A Score-owned Track names its Score instrument.".into());
        }
        super::mixer::normalize_mix(&mut self.gain_db, &mut self.pan)?;
        if self.kind == TrackKind::Audio && self.instrument.is_some() {
            return Err(format!(
                "Audio Track '{}' cannot host an Instrument.",
                self.name
            ));
        }
        if let Some(instrument) = &mut self.instrument {
            instrument::validate_and_normalize(instrument)?;
        }
        plugin::validate_and_normalize_effects(&mut self.effects)?;
        Ok(())
    }
}

/// Stereo panning gain convention for a Track's output.
#[derive(
    Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, TS, schemars::JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum PanLaw {
    #[default]
    EqualPower,
    UnityCenterStereo,
    LinearBalance,
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::arrangement::{Arrangement, AudioClip, Track};
    use crate::domain::asset::{AssetId, mint_asset_id};
    use crate::domain::timeline::{ProjectTimebase, TimelineTick};
    use crate::test_support::{clip_id, device_id, track_id as id};

    fn clip(track_id: &TrackId, asset_id: AssetId) -> AudioClip {
        AudioClip::full_source(
            clip_id("clip:1"),
            "clip".into(),
            track_id.clone(),
            asset_id,
            TimelineTick(0),
            1_000,
            1_000,
        )
    }

    fn arrangement_with_clip(asset: AssetId) -> Arrangement {
        let mut arrangement = Arrangement {
            mixer: Default::default(),
            revision: 0,
            timebase: ProjectTimebase::default(),
            tracks: vec![
                Track::audio(id("main"), "Main".into()),
                Track {
                    ..Track::audio(id("extra"), "Extra".into())
                },
            ],
            audio_clips: Vec::new(),
            midi_clips: Vec::new(),
            automation_lanes: Vec::new(),
            regions: Vec::new(),
            harmony_events: Vec::new(),
            recording_sessions: Vec::new(),
            recording_passes: Vec::new(),
            takes: Vec::new(),
        };
        let mut clip = clip(&id("main"), asset);
        clip.id = clip_id("clip:1");
        clip.start_tick = TimelineTick(1_920);
        arrangement
            .add_audio_clip(clip, |_| true)
            .expect("seed clip is valid");
        arrangement
    }

    #[test]
    fn instrument_track_accepts_a_built_in_instrument() {
        let mut track = Track::instrument(id("track:keys"), "Keys".into());
        track.instrument = Some(
            TrackInstrument::built_in(
                device_id("device:instrument"),
                "Clean Sub Bass".into(),
                "01-clean-sub-bass".into(),
                r#"{"schemaVersion":1}"#.into(),
            )
            .unwrap(),
        );

        assert!(track.validate_and_normalize().is_ok());
    }

    #[test]
    fn audio_track_rejects_a_built_in_instrument() {
        let mut track = Track::audio(id("track:audio"), "Audio".into());
        track.instrument = Some(
            TrackInstrument::built_in(
                device_id("device:instrument"),
                "Clean Sub Bass".into(),
                "01-clean-sub-bass".into(),
                r#"{"schemaVersion":1}"#.into(),
            )
            .unwrap(),
        );

        assert!(track.validate_and_normalize().is_err());
    }

    #[test]
    fn removing_a_track_removes_its_clips_but_keeps_other_tracks() {
        // Arrange
        let mut arrangement = arrangement_with_clip(mint_asset_id());

        // Act
        arrangement.remove_track(&id("main")).unwrap();

        // Assert
        assert_eq!(arrangement.tracks.len(), 1);
        assert_eq!(arrangement.tracks[0].id, id("extra"));
        assert!(arrangement.audio_clips.is_empty());
        assert_eq!(arrangement.revision, 2);
    }

    #[test]
    fn reordering_a_track_keeps_clip_ownership_unchanged() {
        // Arrange
        let mut arrangement = arrangement_with_clip(mint_asset_id());

        // Act
        arrangement.reorder_track(&id("extra"), 0).unwrap();

        // Assert
        assert_eq!(arrangement.tracks[0].id, id("extra"));
        assert_eq!(arrangement.tracks[1].id, id("main"));
        assert_eq!(arrangement.audio_clips[0].track_id, id("main"));
        assert_eq!(arrangement.revision, 2);
    }
}
