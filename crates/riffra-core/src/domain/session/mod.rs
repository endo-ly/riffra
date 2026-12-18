//! Canonical CreativeSession and the production state it owns.
//!
//! [`CreativeSession`] is the canonical production-state model. It holds the
//! [`Arrangement`] and session settings. It deliberately does not own host
//! view state, audio/MIDI file bodies, the Library index, recording files, or
//! background-job state.

mod document;

pub use document::*;

use crate::domain::arrangement::*;
use crate::domain::instrument::{TrackInstrument, TrackInstrumentSource};
use crate::domain::plugin::{EffectDevice, EffectDeviceSource, Vst3Plugin};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

impl CreativeSession {
    /// Visits the persisted plugin of every VST3 device in the Session:
    /// Track instruments, Track effects, Bus effects, and Master effects.
    pub fn for_each_plugin(&self, mut visit: impl FnMut(&Vst3Plugin)) {
        self.for_each_vst3_device(|_, plugin| visit(plugin));
    }

    /// Visits every VST3 device in the Session with its device id.
    pub fn for_each_vst3_device(&self, mut visit: impl FnMut(&crate::DeviceId, &Vst3Plugin)) {
        let mixer = &self.arrangement.mixer;
        for bus in &mixer.buses {
            for device in &bus.effects {
                if let Some(plugin) = device.as_vst3() {
                    visit(&device.id, plugin);
                }
            }
        }
        for device in &mixer.master_effects {
            if let Some(plugin) = device.as_vst3() {
                visit(&device.id, plugin);
            }
        }
        for track in &self.arrangement.tracks {
            if let Some(instrument) = &track.instrument
                && let Some(plugin) = instrument.as_vst3()
            {
                visit(&instrument.id, plugin);
            }
            for device in &track.effects {
                if let Some(plugin) = device.as_vst3() {
                    visit(&device.id, plugin);
                }
            }
        }
    }

    /// Visits every VST3 device in the Session mutably with its device id.
    pub fn for_each_vst3_device_mut(
        &mut self,
        mut visit: impl FnMut(&crate::DeviceId, &mut Vst3Plugin),
    ) {
        let mixer = &mut self.arrangement.mixer;
        for bus in &mut mixer.buses {
            for device in &mut bus.effects {
                let EffectDevice { id, source, .. } = device;
                if let EffectDeviceSource::Vst3(plugin) = source {
                    visit(id, plugin);
                }
            }
        }
        for device in &mut mixer.master_effects {
            let EffectDevice { id, source, .. } = device;
            if let EffectDeviceSource::Vst3(plugin) = source {
                visit(id, plugin);
            }
        }
        for track in &mut self.arrangement.tracks {
            if let Some(instrument) = &mut track.instrument {
                let TrackInstrument {
                    id,
                    source: TrackInstrumentSource::Vst3(plugin),
                    ..
                } = instrument
                else {
                    continue;
                };
                visit(id, plugin);
            }
            for device in &mut track.effects {
                let EffectDevice { id, source, .. } = device;
                if let EffectDeviceSource::Vst3(plugin) = source {
                    visit(id, plugin);
                }
            }
        }
    }
}

/// Session-wide settings that are not clip or track structure.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SessionSettings {
    #[serde(default)]
    pub mixdown: MixdownSettings,
    pub master_db: f64,
}

/// Click sound played by the metronome and the count-in.
#[derive(
    Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, TS, schemars::JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum MetronomeSound {
    /// Short electronic tone.
    #[default]
    Beep,
    /// Struck woodblock.
    Wood,
}

/// The canonical production-state model.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct CreativeSession {
    pub session_id: String,
    pub updated_at_ms: u64,
    #[serde(default)]
    pub project_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub score_source: Option<ScoreSource>,
    pub arrangement: Arrangement,
    pub settings: SessionSettings,
}

/// Original Score document retained as reference alongside editable production state.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ScoreSource {
    pub file_name: String,
    /// The Score body, shared by the revisions that keep it.
    #[ts(type = "string")]
    pub yaml: std::sync::Arc<str>,
    /// Absolute path of the linked Score file at the last successful synchronization.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub path: Option<String>,
    /// Definition path of each `external: true` instrument in the linked Score.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub bindings: std::collections::BTreeMap<String, String>,
    /// Resolved inputs and automation values that produced Score devices.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub production_inputs: std::collections::BTreeMap<String, ScoreProductionInput>,
}

/// Resolved plugin inputs and final state fingerprint for one Score source or effect.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ScoreProductionInput {
    pub fingerprint: String,
    pub state_fingerprint: String,
    pub automation: Vec<ScoreAutomationResolution>,
}

/// Resolved parameter and values for one Score automation declaration.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ScoreAutomationResolution {
    pub parameter_id: String,
    pub values: Vec<f64>,
}

impl Default for SessionSettings {
    fn default() -> Self {
        Self {
            mixdown: MixdownSettings::default(),
            master_db: 0.0,
        }
    }
}

impl SessionSettings {
    pub(crate) fn normalize_master_db(value: f64) -> Result<f64, String> {
        if !value.is_finite() {
            return Err("master gain must be finite".into());
        }
        Ok(value.clamp(-90.0, 0.0))
    }
}

impl CreativeSession {
    /// Creates a fresh session with an empty arrangement and neutral playback
    /// settings.
    pub fn new(now_ms: u64) -> Self {
        Self {
            score_source: None,
            session_id: format!("session-{now_ms}"),
            updated_at_ms: now_ms,
            project_name: None,
            arrangement: Arrangement::default(),
            settings: SessionSettings::default(),
        }
    }

    /// Returns an empty session preserving project identity and advancing its revision.
    pub fn emptied(&self) -> Self {
        Self {
            score_source: None,
            session_id: self.session_id.clone(),
            project_name: self.project_name.clone(),
            updated_at_ms: self.updated_at_ms,
            arrangement: Arrangement {
                revision: self.arrangement.revision + 1,
                ..Arrangement::default()
            },
            settings: SessionSettings::default(),
        }
    }

    /// Names the first part of the state a linked Score owns that differs.
    ///
    /// Everything in the song is compared except the identity and timestamps
    /// of the session, the revision counter, the stored Score source, and the
    /// recording records.
    pub fn score_owned_difference(&self, other: &Self) -> Option<&'static str> {
        let Arrangement {
            revision: _,
            timebase,
            tracks,
            mixer,
            audio_clips,
            midi_clips,
            automation_lanes,
            regions,
            harmony_events,
            recording_sessions: _,
            recording_passes: _,
            takes: _,
        } = &self.arrangement;
        let candidate = &other.arrangement;
        [
            (self.project_name == other.project_name, "projectName"),
            (*timebase == candidate.timebase, "arrangement.timebase"),
            (*mixer == candidate.mixer, "arrangement.mixer"),
            (
                self.settings.master_db == other.settings.master_db,
                "settings.masterDb",
            ),
            (
                self.settings.mixdown == other.settings.mixdown,
                "settings.mixdown",
            ),
            (
                *audio_clips == candidate.audio_clips,
                "arrangement.audioClips",
            ),
            (*regions == candidate.regions, "arrangement.regions"),
            (
                *harmony_events == candidate.harmony_events,
                "arrangement.harmonyEvents",
            ),
            (
                *automation_lanes == candidate.automation_lanes,
                "arrangement.automationLanes",
            ),
            (*tracks == candidate.tracks, "arrangement.tracks"),
            (*midi_clips == candidate.midi_clips, "arrangement.midiClips"),
        ]
        .into_iter()
        .find_map(|(equal, path)| (!equal).then_some(path))
    }

    /// Validates production rules and normalizes clamped values, mirroring the
    /// guarantees the canonical session model enforces on load/save.
    ///
    /// # Errors
    /// Returns a description of the first violated rule.
    pub fn validate_and_normalize(mut self) -> Result<Self, String> {
        if self.session_id.trim().is_empty() {
            return Err("Session id must not be empty.".into());
        }
        let settings = &mut self.settings;
        settings.mixdown.validate()?;
        settings.master_db = SessionSettings::normalize_master_db(settings.master_db)?;

        Arrangement::validate_and_normalize(&mut self.arrangement)?;
        Ok(self)
    }
}

/// Pace at which the offline renderer executes its execution graph.
#[derive(
    Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, TS, schemars::JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum RenderMode {
    /// Processes the requested range as fast as the machine allows. Default.
    #[default]
    Offline,
    /// Processes the requested range at wall-clock speed so asynchronous synthesizers keep
    /// their background pipeline fed.
    Realtime,
}

/// Project-wide master mix envelope.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct MixdownSettings {
    pub musical_end_tick: u64,
    pub fade_out_seconds: f64,
    pub mastering: Option<LoudnessMastering>,
}

/// Integrated loudness, peak ceiling, and optional loudness-range targets.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct LoudnessMastering {
    pub integrated_lufs: f64,
    pub true_peak_db: f64,
    pub loudness_range_lu: Option<f64>,
}

impl MixdownSettings {
    pub(crate) fn validate(&self) -> Result<(), String> {
        if !self.fade_out_seconds.is_finite() || self.fade_out_seconds < 0.0 {
            return Err("invalid mixdown settings".into());
        }
        if let Some(master) = &self.mastering
            && (!master.integrated_lufs.is_finite()
                || !(-70.0..=-5.0).contains(&master.integrated_lufs)
                || !master.true_peak_db.is_finite()
                || !(-9.0..=0.0).contains(&master.true_peak_db)
                || master
                    .loudness_range_lu
                    .is_some_and(|value| !value.is_finite() || value < 0.0))
        {
            return Err("invalid loudness mastering targets".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::timeline::TimelineTick;
    use crate::test_support::{
        automation_lane_id, clip_id, device_id, recording_session_id, track_id,
    };

    fn linked_session() -> CreativeSession {
        let mut session = CreativeSession::new(1);
        session.score_source = Some(ScoreSource {
            file_name: "song.yaml".into(),
            yaml: "meta: {}".into(),
            path: Some("/scores/song.yaml".into()),
            bindings: Default::default(),
            production_inputs: Default::default(),
        });
        let mut lead = Track::instrument(track_id("track:lead"), "Lead".into());
        lead.score_instrument = Some("lead".into());
        session.arrangement.tracks.push(lead);
        session.arrangement.midi_clips.push(MidiClip {
            id: clip_id("clip:lead"),
            name: "lead".into(),
            track_id: track_id("track:lead"),
            asset_id: None,
            start_tick: TimelineTick(0),
            duration_ticks: 480,
            notes: Vec::new(),
            events: Vec::new(),
            instrument_control_events: Vec::new(),
            muted: false,
            loop_enabled: false,
            recording_take_id: None,
        });
        session
    }

    #[test]
    fn master_gain_is_clamped_to_the_supported_range() {
        // Arrange
        let mut session = CreativeSession::new(123);
        session.settings.master_db = 10.0;

        // Act
        let normalized = session.validate_and_normalize().unwrap();

        // Assert
        assert_eq!(normalized.settings.master_db, 0.0);
    }

    #[test]
    fn score_owned_difference_ignores_identity_recordings_and_the_score_body() {
        // Arrange
        let session = linked_session();
        let mut other = session.clone();
        other.session_id = "session-other".into();
        other.updated_at_ms += 1;
        other.arrangement.revision += 1;
        other.score_source.as_mut().unwrap().yaml = "meta: {title: Edited}".into();
        other
            .arrangement
            .recording_sessions
            .push(crate::RecordingSessionRecord {
                id: recording_session_id("recording:1"),
                start_tick: TimelineTick(0),
                track_slots: Vec::new(),
                pass_ids: Vec::new(),
            });

        // Act and assert
        assert_eq!(session.score_owned_difference(&other), None);
    }

    #[test]
    fn score_owned_difference_names_the_first_differing_part() {
        // Arrange
        let session = linked_session();
        let mut muted_clip = session.clone();
        muted_clip.arrangement.midi_clips[0].muted = true;
        let mut looped_clip = session.clone();
        looped_clip.arrangement.midi_clips[0].loop_enabled = true;
        let mut added_track = session.clone();
        added_track
            .arrangement
            .tracks
            .push(Track::audio(track_id("track:extra"), "Extra".into()));
        let mut gain = session.clone();
        gain.arrangement.tracks[0].gain_db = -6.0;
        let mut automated = session.clone();
        automated.arrangement.automation_lanes.push(AutomationLane {
            id: automation_lane_id("automation:cutoff"),
            target: AutomationTarget::DeviceParameter {
                device_id: device_id("device:lead"),
                parameter_id: "cutoff".into(),
            },
            interpolation: AutomationInterpolation::Step,
            points: Vec::new(),
        });
        let mut faded = session.clone();
        faded.settings.mixdown.fade_out_seconds = 1.0;
        let mut mastered = session.clone();
        mastered.settings.master_db = -6.0;
        let mut renamed = session.clone();
        renamed.project_name = Some("Renamed".into());

        // Act and assert
        for (candidate, path) in [
            (muted_clip, "arrangement.midiClips"),
            (looped_clip, "arrangement.midiClips"),
            (added_track, "arrangement.tracks"),
            (gain, "arrangement.tracks"),
            (automated, "arrangement.automationLanes"),
            (faded, "settings.mixdown"),
            (mastered, "settings.masterDb"),
            (renamed, "projectName"),
        ] {
            assert_eq!(session.score_owned_difference(&candidate), Some(path));
        }
    }

    #[test]
    fn emptied_preserves_identity_and_resets_contents() {
        let mut session = CreativeSession::new(123);
        session.project_name = Some("Song".into());
        session.arrangement.revision = 42;
        session.settings.master_db = -12.0;

        let emptied = session.emptied();

        let mut expected = CreativeSession::new(123);
        expected.project_name = session.project_name.clone();
        expected.arrangement.revision = 43;
        assert_eq!(emptied, expected);
    }
}
