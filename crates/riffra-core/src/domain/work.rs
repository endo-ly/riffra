//! Work state: settings for listening, recording, and display that are not part of the song.

use crate::DomainError;
use crate::domain::arrangement::{AudioInputRoute, MidiInputRoute, MonitoringState, TrackKind};
use crate::domain::ids::TrackId;
use crate::domain::session::{CreativeSession, MetronomeSound};
use crate::domain::timeline::{TimelineLoopRange, TimelinePunchRange, TimelineTick, rescale_tick};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use ts_rs::TS;

const MAX_MARKERS: usize = 256;
const MAX_COUNT_IN_BEATS: u8 = 8;
const MAX_NOTE_CHARS: usize = 16_384;

/// A named timeline marker. Markers hold no audio processing impact; they are
/// authoring metadata rendered on the Time Ruler.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Marker {
    pub id: String,
    pub name: String,
    pub tick: u64,
}

/// Settings for listening, recording, and display that are not part of the song.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct WorkState {
    /// PPQ in which the ticks of this state are expressed.
    pub ppq: u32,
    pub loop_range: TimelineLoopRange,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub punch_range: Option<TimelinePunchRange>,
    pub markers: Vec<Marker>,
    pub count_in_beats: u8,
    pub metronome_enabled: bool,
    pub metronome_sound: MetronomeSound,
    pub note: String,
    pub render: RenderConditions,
    /// Per-Track work state; a Track without an entry uses `TrackWork::default()`.
    pub tracks: BTreeMap<TrackId, TrackWork>,
    /// Per-Bus work state; a Bus without an entry uses `BusWork::default()`.
    pub buses: BTreeMap<String, BusWork>,
}

/// Work state of one Track.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TrackWork {
    pub muted: bool,
    pub solo: bool,
    pub armed: bool,
    pub monitoring: MonitoringState,
    /// Presentation color as `#rrggbb`. `None` delegates automatic coloring
    /// to the presentation layer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub audio_input: Option<AudioInputRoute>,
    pub midi_input: MidiInputRoute,
}

/// Work state of one mixing Bus.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct BusWork {
    pub muted: bool,
    pub solo: bool,
}

/// Execution conditions of an offline render that the song does not define.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RenderConditions {
    pub tail_seconds: f64,
    pub sample_rate: Option<u32>,
    pub block_size: Option<u32>,
}

impl RenderConditions {
    /// Validates the execution conditions.
    ///
    /// # Errors
    /// Returns a description of the violated rule.
    pub(crate) fn validate(&self) -> Result<(), String> {
        if !self.tail_seconds.is_finite()
            || self.tail_seconds < 0.0
            || self.sample_rate == Some(0)
            || self.block_size == Some(0)
        {
            return Err("invalid render conditions".into());
        }
        Ok(())
    }
}

impl WorkState {
    /// Creates the default work state of a song.
    pub fn for_song(session: &CreativeSession) -> Self {
        Self {
            ppq: session.arrangement.timebase.ppq,
            loop_range: TimelineLoopRange::default(),
            punch_range: None,
            markers: Vec::new(),
            count_in_beats: 0,
            metronome_enabled: false,
            metronome_sound: MetronomeSound::default(),
            note: String::new(),
            render: RenderConditions::default(),
            tracks: BTreeMap::new(),
            buses: BTreeMap::new(),
        }
    }

    /// Returns the work state of one Track, or the default for a Track without an entry.
    pub fn track(&self, id: &TrackId) -> TrackWork {
        self.tracks.get(id).cloned().unwrap_or_default()
    }

    /// Returns the work state of one Track, creating the default entry when it is missing.
    pub fn track_mut(&mut self, id: &TrackId) -> &mut TrackWork {
        self.tracks.entry(id.clone()).or_default()
    }

    /// Returns the work state of one Bus, or the default for a Bus without an entry.
    pub fn bus(&self, id: &str) -> BusWork {
        self.buses.get(id).copied().unwrap_or_default()
    }

    /// Returns the work state of one Bus, creating the default entry when it is missing.
    pub fn bus_mut(&mut self, id: &str) -> &mut BusWork {
        self.buses.entry(id.to_owned()).or_default()
    }

    /// Converts the ticks of this state to `ppq`.
    ///
    /// # Errors
    /// Returns an error when a position cannot be represented exactly.
    pub fn rescale_to(&mut self, ppq: u32) -> Result<(), DomainError> {
        if self.ppq == ppq {
            return Ok(());
        }
        let from = self.ppq;
        let scale = |tick: &mut u64| -> Result<(), DomainError> {
            *tick = rescale_tick(*tick, from, ppq)?;
            Ok(())
        };
        let mut candidate = self.clone();
        scale(&mut candidate.loop_range.start_tick.0)?;
        scale(&mut candidate.loop_range.end_tick.0)?;
        if let Some(range) = &mut candidate.punch_range {
            scale(&mut range.start_tick.0)?;
            scale(&mut range.end_tick.0)?;
        }
        for marker in &mut candidate.markers {
            scale(&mut marker.tick)?;
        }
        candidate.ppq = ppq;
        *self = candidate;
        Ok(())
    }

    /// Converts the ticks of this state to `ppq`, rounding to the nearest
    /// representable position.
    pub(crate) fn rescale_nearest(&mut self, ppq: u32) {
        if self.ppq == ppq {
            return;
        }
        let from = u128::from(self.ppq.max(1));
        let to = u128::from(ppq);
        let scale = |tick: &mut u64| {
            *tick = u64::try_from((u128::from(*tick) * to + from / 2) / from).unwrap_or(u64::MAX);
        };
        scale(&mut self.loop_range.start_tick.0);
        scale(&mut self.loop_range.end_tick.0);
        if let Some(range) = &mut self.punch_range {
            scale(&mut range.start_tick.0);
            scale(&mut range.end_tick.0);
        }
        for marker in &mut self.markers {
            scale(&mut marker.tick);
        }
        self.ppq = ppq;
    }

    /// Replaces the transport loop selection.
    ///
    /// # Errors
    /// Returns an error when an enabled range has no positive duration.
    pub fn update_loop_range(
        &mut self,
        enabled: bool,
        start_tick: TimelineTick,
        end_tick: TimelineTick,
    ) -> Result<(), DomainError> {
        if enabled && end_tick <= start_tick {
            return Err(DomainError::InvalidClip(
                "Enabled loop range must have a positive duration.".into(),
            ));
        }
        self.loop_range = TimelineLoopRange {
            enabled,
            start_tick,
            end_tick,
        };
        Ok(())
    }

    /// Sets or clears the non-destructive punch recording range.
    ///
    /// # Errors
    /// Returns an error when an enabled range has no positive duration.
    pub fn update_punch_range(
        &mut self,
        enabled: bool,
        start_tick: TimelineTick,
        end_tick: TimelineTick,
    ) -> Result<(), DomainError> {
        if enabled && end_tick <= start_tick {
            return Err(DomainError::InvalidClip(
                "Punch range must have a positive duration.".into(),
            ));
        }
        self.punch_range = enabled.then_some(TimelinePunchRange {
            start_tick,
            end_tick,
        });
        Ok(())
    }

    /// Validates and normalizes this state against the song it accompanies.
    ///
    /// Entries of Tracks and Buses that the song does not contain are kept
    /// unchecked, so that undoing a removal restores their settings. Entries
    /// equal to the default are dropped, so that equal states compare equal.
    ///
    /// # Errors
    /// Returns a description of the first violated rule.
    pub fn validate_and_normalize(mut self, song: &CreativeSession) -> Result<Self, String> {
        if self.ppq != song.arrangement.timebase.ppq {
            return Err("Work state ticks must use the PPQ of the song.".into());
        }
        if self.loop_range.enabled && self.loop_range.end_tick <= self.loop_range.start_tick {
            return Err("Enabled loop range must have a positive duration.".into());
        }
        if let Some(punch_range) = self.punch_range
            && punch_range.end_tick <= punch_range.start_tick
        {
            return Err("Punch range must have a positive duration.".into());
        }
        if self.count_in_beats > MAX_COUNT_IN_BEATS {
            return Err("Count-in must be between 0 and 8 beats.".into());
        }
        if let Some((boundary, _)) = self.note.char_indices().nth(MAX_NOTE_CHARS) {
            self.note.truncate(boundary);
        }
        self.render.validate()?;
        if self.markers.len() > MAX_MARKERS {
            return Err("An arrangement cannot contain more than 256 markers.".into());
        }
        self.markers.sort_by_key(|marker| marker.tick);
        self.markers.retain(|marker| !marker.id.trim().is_empty());
        for marker in &mut self.markers {
            let name: String = marker.name.trim().chars().take(80).collect();
            marker.name = if name.is_empty() {
                "Marker".into()
            } else {
                name
            };
        }
        for track in &song.arrangement.tracks {
            let Some(work) = self.tracks.get_mut(&track.id) else {
                continue;
            };
            if track.kind == TrackKind::Instrument {
                work.audio_input = None;
            }
            if work
                .midi_input
                .channel
                .is_some_and(|channel| !(1..=16).contains(&channel))
            {
                work.midi_input.channel = None;
            }
        }
        self.tracks.retain(|_, work| *work != TrackWork::default());
        self.buses.retain(|_, work| *work != BusWork::default());
        Ok(self)
    }

    /// Drops the Track and Bus entries whose ID is not in `ids`.
    pub fn retain_ids(&mut self, ids: &BTreeSet<String>) {
        self.tracks.retain(|id, _| ids.contains(id.as_str()));
        self.buses.retain(|id, _| ids.contains(id));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::arrangement::Track;
    use crate::test_support::track_id;

    #[test]
    fn rescale_to_converts_every_tick_and_rejects_inexact_positions() {
        // Arrange
        let session = CreativeSession::new(1);
        let mut work = WorkState::for_song(&session);
        work.loop_range = TimelineLoopRange {
            enabled: true,
            start_tick: TimelineTick(960),
            end_tick: TimelineTick(1_920),
        };
        work.punch_range = Some(TimelinePunchRange {
            start_tick: TimelineTick(480),
            end_tick: TimelineTick(960),
        });
        work.markers.push(Marker {
            id: "marker:1".into(),
            name: "A".into(),
            tick: 1_440,
        });

        // Act
        let mut doubled = work.clone();
        doubled.rescale_to(1_920).unwrap();
        let mut inexact = work.clone();
        let error = inexact.rescale_to(7);

        // Assert
        assert_eq!(doubled.ppq, 1_920);
        assert_eq!(doubled.loop_range.end_tick, TimelineTick(3_840));
        assert_eq!(doubled.punch_range.unwrap().start_tick, TimelineTick(960));
        assert_eq!(doubled.markers[0].tick, 2_880);
        assert!(error.is_err());
        assert_eq!(inexact, work);
    }

    #[test]
    fn validation_enforces_the_work_rules_and_normalizes_markers_and_note() {
        // Arrange
        let session = CreativeSession::new(1);
        let valid = WorkState::for_song(&session);
        let mut stale_ppq = valid.clone();
        stale_ppq.ppq = 480;
        let mut empty_loop = valid.clone();
        empty_loop.loop_range.enabled = true;
        let mut empty_punch = valid.clone();
        empty_punch.punch_range = Some(TimelinePunchRange {
            start_tick: TimelineTick(10),
            end_tick: TimelineTick(10),
        });
        let mut count_in = valid.clone();
        count_in.count_in_beats = 9;
        let mut tail = valid.clone();
        tail.render.tail_seconds = f64::NAN;
        let mut block = valid.clone();
        block.render.block_size = Some(0);

        // Act and assert
        for invalid in [stale_ppq, empty_loop, empty_punch, count_in, tail, block] {
            assert!(invalid.validate_and_normalize(&session).is_err());
        }
        let mut messy = valid;
        messy.note = "あ".repeat(MAX_NOTE_CHARS + 1);
        messy.markers = vec![
            Marker {
                id: "marker:late".into(),
                name: "  ".into(),
                tick: 20,
            },
            Marker {
                id: " ".into(),
                name: "dropped".into(),
                tick: 5,
            },
            Marker {
                id: "marker:early".into(),
                name: " Intro ".into(),
                tick: 10,
            },
        ];
        let normalized = messy.validate_and_normalize(&session).unwrap();
        assert_eq!(normalized.note.chars().count(), MAX_NOTE_CHARS);
        assert_eq!(
            normalized
                .markers
                .iter()
                .map(|marker| (marker.name.as_str(), marker.tick))
                .collect::<Vec<_>>(),
            [("Intro", 10), ("Marker", 20)]
        );
    }

    #[test]
    fn validation_normalizes_entries_of_song_tracks_and_keeps_removed_entries() {
        // Arrange
        let mut session = CreativeSession::new(1);
        session
            .arrangement
            .tracks
            .push(Track::instrument(track_id("track:keys"), "Keys".into()));
        let mut work = WorkState::for_song(&session);
        work.track_mut(&track_id("track:keys")).audio_input =
            Some(AudioInputRoute { channel_index: 0 });
        work.track_mut(&track_id("track:keys")).midi_input.channel = Some(99);
        work.track_mut(&track_id("track:removed"))
            .midi_input
            .channel = Some(99);

        // Act
        let normalized = work.validate_and_normalize(&session).unwrap();

        // Assert
        assert!(!normalized.tracks.contains_key(&track_id("track:keys")));
        assert_eq!(
            normalized
                .track(&track_id("track:removed"))
                .midi_input
                .channel,
            Some(99)
        );
    }

    #[test]
    fn retain_ids_drops_entries_outside_the_set() {
        // Arrange
        let mut work = WorkState::for_song(&CreativeSession::new(1));
        work.track_mut(&track_id("track:kept")).muted = true;
        work.track_mut(&track_id("track:gone")).muted = true;
        work.bus_mut("bus:gone").solo = true;
        let ids = BTreeSet::from(["track:kept".to_owned()]);

        // Act
        work.retain_ids(&ids);

        // Assert
        assert_eq!(
            work.tracks.keys().map(TrackId::as_str).collect::<Vec<_>>(),
            ["track:kept"]
        );
        assert!(work.buses.is_empty());
        assert!(work.track(&track_id("track:gone")) == TrackWork::default());
    }
}
