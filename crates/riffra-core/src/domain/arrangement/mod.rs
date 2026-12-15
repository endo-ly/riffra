//! Arrangement, Track, Clip, MIDI, and automation domain models.

use crate::DomainError;
use crate::domain::asset::AssetId;
use crate::domain::ids::{ClipId, RecordingSessionId, TakeId, TrackId};
use crate::domain::music::HarmonyEvent;
use crate::domain::recording::*;
use crate::domain::timeline::{FrameDuration, FrameRange, ProjectTimebase, TimelineTick};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use ts_rs::TS;

pub(crate) const MAX_MIDI_NOTES_PER_CLIP: usize = 200_000;

mod audio_clip;
mod automation;
mod midi_clip;
mod mixer;
mod track;

pub use audio_clip::{AudioClip, AudioClipMove, AudioClipPatch, FadeShape};
pub use automation::{
    AutomationInterpolation, AutomationLane, AutomationPoint, AutomationTarget, BusMixParameter,
    TrackMixParameter,
};
pub use midi_clip::{
    InstrumentControlEvent, InstrumentControlEventKind, KeySwitchMode, MIDI_DATA_MAX,
    MIDI_VELOCITY_MIN, MidiClip, MidiClipMove, MidiClipPatch, MidiEvent, MidiEventKind, MidiNote,
};
pub(crate) use mixer::normalize_gain;
pub use mixer::{
    EffectOwner, MixBus, MixBusKind, MixBusPatch, Mixer, Send, SendPatch, SendPosition,
    SidechainSend, SidechainSendPatch,
};
pub use track::{
    AudioInputRoute, MidiInputRoute, MonitoringState, PanLaw, Track, TrackKind, TrackPatch,
};

/// The Arrange workspace's production state.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Arrangement {
    pub revision: u64,
    pub timebase: ProjectTimebase,
    pub tracks: Vec<Track>,
    #[serde(default)]
    pub mixer: Mixer,
    pub audio_clips: Vec<AudioClip>,
    pub midi_clips: Vec<MidiClip>,
    pub automation_lanes: Vec<AutomationLane>,
    pub regions: Vec<TimelineRegion>,
    pub harmony_events: Vec<HarmonyEvent>,
    pub recording_sessions: Vec<RecordingSessionRecord>,
    pub recording_passes: Vec<RecordingPassRecord>,
    pub takes: Vec<RecordingTakeRecord>,
}

/// The owned entity that references an Asset.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AssetReferenceOwner<'a> {
    AudioClip(&'a ClipId),
    MidiClip(&'a ClipId),
    Take(&'a TakeId),
}

/// A named half-open range on the project timeline.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TimelineRegion {
    pub id: String,
    pub name: String,
    #[ts(type = "number")]
    pub start_tick: TimelineTick,
    #[ts(type = "number")]
    pub end_tick: TimelineTick,
}

impl Arrangement {
    /// Replaces the project-wide musical clock used by the ruler and runtime.
    /// Audio clip frame durations remain unchanged; only their musical display
    /// positions are recalculated by consumers of the timebase.
    /// A PPQ change must retain the existing tempo and meter maps in their old
    /// tick units; all musical coordinates, including map positions, are then
    /// rescaled together. Edit the maps in a separate call at the desired PPQ.
    ///
    /// # Errors
    /// Returns an error for an invalid clock, simultaneous PPQ and map edits,
    /// or musical coordinates that cannot be rescaled exactly.
    pub fn update_timebase(&mut self, timebase: ProjectTimebase) -> Result<(), DomainError> {
        if timebase.validate().is_err() {
            return Err(DomainError::InvalidClip(
                "Arrangement timebase is invalid.".into(),
            ));
        }
        if self.timebase.ppq != timebase.ppq {
            if timebase.tempo_changes != self.timebase.tempo_changes
                || timebase.time_signature_changes != self.timebase.time_signature_changes
            {
                return Err(DomainError::InvalidClip(
                    "change ppq and tempo or meter maps in separate operations".into(),
                ));
            }
            let mut candidate = self.clone();
            candidate.rescale_ticks(timebase.ppq)?;
            candidate.timebase.ppq = timebase.ppq;
            candidate.revision = candidate.revision.saturating_add(1);
            *self = candidate;
            return Ok(());
        }
        self.timebase = timebase;
        self.revision = self.revision.saturating_add(1);
        Ok(())
    }

    fn rescale_ticks(&mut self, ppq: u32) -> Result<(), DomainError> {
        let previous_ppq = self.timebase.ppq;
        self.map_ticks(|tick| super::timeline::rescale_tick(tick, previous_ppq, ppq))
    }

    /// Replaces every musical tick the Arrangement stores, including the
    /// positions of its tempo and meter maps, with `map(tick)`.
    pub(crate) fn map_ticks<E>(
        &mut self,
        mut map: impl FnMut(u64) -> Result<u64, E>,
    ) -> Result<(), E> {
        let mut scale = |tick: &mut u64| -> Result<(), E> {
            *tick = map(*tick)?;
            Ok(())
        };
        for change in &mut self.timebase.tempo_changes {
            scale(&mut change.tick)?;
        }
        for change in &mut self.timebase.time_signature_changes {
            scale(&mut change.tick)?;
        }
        for clip in &mut self.audio_clips {
            scale(&mut clip.start_tick.0)?;
        }
        for clip in &mut self.midi_clips {
            scale(&mut clip.start_tick.0)?;
            scale(&mut clip.duration_ticks)?;
            for note in &mut clip.notes {
                scale(&mut note.start_tick.0)?;
                scale(&mut note.duration_ticks)?;
            }
            for event in &mut clip.events {
                scale(&mut event.tick.0)?;
            }
            for event in &mut clip.instrument_control_events {
                scale(&mut event.tick.0)?;
                if let InstrumentControlEventKind::ParameterRamp { duration_ticks, .. } =
                    &mut event.kind
                {
                    scale(duration_ticks)?;
                }
            }
        }
        for lane in &mut self.automation_lanes {
            for point in &mut lane.points {
                scale(&mut point.tick.0)?;
            }
        }
        for region in &mut self.regions {
            scale(&mut region.start_tick.0)?;
            scale(&mut region.end_tick.0)?;
        }
        for event in &mut self.harmony_events {
            scale(&mut event.start_tick.0)?;
            scale(&mut event.end_tick.0)?;
        }
        for session in &mut self.recording_sessions {
            scale(&mut session.start_tick.0)?;
        }
        for pass in &mut self.recording_passes {
            scale(&mut pass.start_tick.0)?;
            scale(&mut pass.duration_ticks)?;
        }
        for take in &mut self.takes {
            scale(&mut take.start_tick.0)?;
            scale(&mut take.duration_ticks)?;
        }
        Ok(())
    }

    /// Visits every Asset reference the Arrangement owns with the reference's
    /// owner and expected Asset kind.
    pub fn visit_asset_references(
        &self,
        mut visit: impl FnMut(AssetReferenceOwner<'_>, &AssetId, crate::AssetKind),
    ) {
        for clip in &self.audio_clips {
            visit(
                AssetReferenceOwner::AudioClip(&clip.id),
                &clip.asset_id,
                crate::AssetKind::Audio,
            );
        }
        for clip in &self.midi_clips {
            if let Some(asset_id) = clip.asset_id.as_ref() {
                visit(
                    AssetReferenceOwner::MidiClip(&clip.id),
                    asset_id,
                    crate::AssetKind::Midi,
                );
            }
        }
        for take in &self.takes {
            if let Some(source) = take.raw_audio.as_ref() {
                visit(
                    AssetReferenceOwner::Take(&take.id),
                    &source.asset_id,
                    crate::AssetKind::Audio,
                );
            }
            if let Some(source) = take.processed_audio.as_ref() {
                visit(
                    AssetReferenceOwner::Take(&take.id),
                    &source.asset_id,
                    crate::AssetKind::Audio,
                );
            }
            if let Some(asset_id) = take.midi_asset_id.as_ref() {
                visit(
                    AssetReferenceOwner::Take(&take.id),
                    asset_id,
                    crate::AssetKind::Midi,
                );
            }
        }
    }

    /// Visits every Asset reference the Arrangement owns: the Asset of each
    /// clip and the sources of each Take.
    pub(crate) fn visit_asset_ids_mut(&mut self, mut visit: impl FnMut(&mut AssetId)) {
        for clip in &mut self.audio_clips {
            visit(&mut clip.asset_id);
        }
        for clip in &mut self.midi_clips {
            if let Some(asset_id) = clip.asset_id.as_mut() {
                visit(asset_id);
            }
        }
        for take in &mut self.takes {
            if let Some(source) = take.raw_audio.as_mut() {
                visit(&mut source.asset_id);
            }
            if let Some(source) = take.processed_audio.as_mut() {
                visit(&mut source.asset_id);
            }
            if let Some(asset_id) = take.midi_asset_id.as_mut() {
                visit(asset_id);
            }
        }
    }

    /// Validates a named timeline range without imposing a section taxonomy.
    ///
    /// # Errors
    ///
    /// Returns an error when the region has an empty id or name, or when its
    /// end is not after its start.
    pub fn validate_region(&self, region: &TimelineRegion) -> Result<(), DomainError> {
        if region.id.trim().is_empty()
            || region.name.trim().is_empty()
            || region.end_tick <= region.start_tick
        {
            return Err(DomainError::InvalidTimelineRegion(
                "regions require an id, a name, and a positive range".into(),
            ));
        }
        Ok(())
    }

    /// Adds a named range to the arrangement.
    ///
    /// # Errors
    ///
    /// Returns an error when the region is invalid or its id is already in
    /// use.
    pub fn add_region(&mut self, region: TimelineRegion) -> Result<(), DomainError> {
        self.validate_region(&region)?;
        if self.regions.iter().any(|existing| existing.id == region.id) {
            return Err(DomainError::InvalidTimelineRegion(
                "region ids must be unique".into(),
            ));
        }
        self.regions.push(region);
        self.revision = self.revision.saturating_add(1);
        Ok(())
    }

    /// Updates a named range while preserving its identity.
    ///
    /// # Errors
    ///
    /// Returns an error when the region is missing or the updated region is
    /// invalid.
    pub fn update_region(
        &mut self,
        region_id: &str,
        name: Option<String>,
        start_tick: Option<TimelineTick>,
        end_tick: Option<TimelineTick>,
    ) -> Result<(), DomainError> {
        let index = self
            .regions
            .iter()
            .position(|region| region.id == region_id)
            .ok_or_else(|| {
                DomainError::InvalidTimelineRegion(format!(
                    "region '{region_id}' is not registered"
                ))
            })?;
        let mut region = self.regions[index].clone();
        if let Some(name) = name {
            region.name = name;
        }
        if let Some(start_tick) = start_tick {
            region.start_tick = start_tick;
        }
        if let Some(end_tick) = end_tick {
            region.end_tick = end_tick;
        }
        self.validate_region(&region)?;
        self.regions[index] = region;
        self.revision = self.revision.saturating_add(1);
        Ok(())
    }

    /// Removes a named range from the arrangement.
    ///
    /// # Errors
    ///
    /// Returns an error when the region is not registered.
    pub fn remove_region(&mut self, region_id: &str) -> Result<(), DomainError> {
        let before = self.regions.len();
        self.regions.retain(|region| region.id != region_id);
        if self.regions.len() == before {
            return Err(DomainError::InvalidTimelineRegion(format!(
                "region '{region_id}' is not registered"
            )));
        }
        self.revision = self.revision.saturating_add(1);
        Ok(())
    }

    /// Adds harmony events as one arrangement edit.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError::InvalidHarmony`] when an event is invalid or an
    /// id is duplicated.
    pub fn add_harmony_events(&mut self, events: Vec<HarmonyEvent>) -> Result<(), DomainError> {
        if events.is_empty() {
            return Err(DomainError::InvalidHarmony(
                "at least one harmony event is required".into(),
            ));
        }
        let mut ids = self
            .harmony_events
            .iter()
            .map(|event| event.id.as_str())
            .collect::<HashSet<_>>();
        for event in &events {
            event.validate()?;
            if !ids.insert(event.id.as_str()) {
                return Err(DomainError::InvalidHarmony(
                    "harmony event ids must be unique".into(),
                ));
            }
        }
        self.harmony_events.extend(events);
        self.revision = self.revision.saturating_add(1);
        Ok(())
    }

    /// Replaces one harmony event while preserving its identity.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError::InvalidHarmony`] when the event is missing or
    /// invalid.
    pub fn update_harmony_event(
        &mut self,
        event_id: &str,
        event: HarmonyEvent,
    ) -> Result<(), DomainError> {
        let index = self
            .harmony_events
            .iter()
            .position(|existing| existing.id == event_id)
            .ok_or_else(|| {
                DomainError::InvalidHarmony(format!("harmony event '{event_id}' is not registered"))
            })?;
        if event.id != event_id {
            return Err(DomainError::InvalidHarmony(
                "harmony event identity cannot be changed".into(),
            ));
        }
        event.validate()?;
        self.harmony_events[index] = event;
        self.revision = self.revision.saturating_add(1);
        Ok(())
    }

    /// Removes one or more harmony events atomically.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError::InvalidHarmony`] when the id list is empty,
    /// contains duplicates, or references a missing event.
    pub fn remove_harmony_events(&mut self, event_ids: Vec<String>) -> Result<(), DomainError> {
        if event_ids.is_empty() {
            return Err(DomainError::InvalidHarmony(
                "at least one harmony event id is required".into(),
            ));
        }
        let ids = event_ids.iter().map(String::as_str).collect::<HashSet<_>>();
        if ids.len() != event_ids.len()
            || event_ids.iter().any(|id| id.trim().is_empty())
            || event_ids
                .iter()
                .any(|id| !self.harmony_events.iter().any(|event| event.id == *id))
        {
            return Err(DomainError::InvalidHarmony(
                "harmony event ids must be unique and registered".into(),
            ));
        }
        self.harmony_events
            .retain(|event| !ids.contains(event.id.as_str()));
        self.revision = self.revision.saturating_add(1);
        Ok(())
    }

    /// Removes a track and every timeline object hosted by it.
    ///
    /// Source Assets are not touched; only arrangement references are removed.
    ///
    /// # Errors
    /// Returns [`DomainError::UnknownTrack`] when `track_id` is not registered.
    pub fn remove_track(&mut self, track_id: &TrackId) -> Result<(), DomainError> {
        let index = self
            .tracks
            .iter()
            .position(|track| track.id == *track_id)
            .ok_or_else(|| DomainError::UnknownTrack(track_id.to_string()))?;
        let track = &self.tracks[index];
        let removed_sidechain_ids = self
            .mixer
            .sidechain_sends
            .iter()
            .filter(|send| {
                send.source_track_id == *track_id
                    || track
                        .effects
                        .iter()
                        .any(|effect| effect.id == send.target_device_id)
            })
            .map(|send| send.id.as_str())
            .collect::<HashSet<_>>();
        self.automation_lanes.retain(|lane| {
            !lane
                .target
                .is_on_track(track, &self.mixer.sends, &self.mixer.sidechain_sends)
                && !matches!(
                    &lane.target,
                    AutomationTarget::SidechainSendLevel { sidechain_send_id }
                        if removed_sidechain_ids.contains(sidechain_send_id.as_str())
                )
        });
        self.mixer.sidechain_sends.retain(|send| {
            send.source_track_id != *track_id
                && !track
                    .effects
                    .iter()
                    .any(|effect| effect.id == send.target_device_id)
        });
        self.tracks.remove(index);
        self.mixer.sends.retain(|send| send.track_id != *track_id);
        for consumer in &mut self.tracks {
            consumer
                .external_audio_source_track_ids
                .retain(|source| source != track_id);
        }
        self.audio_clips.retain(|clip| clip.track_id != *track_id);
        self.midi_clips.retain(|clip| clip.track_id != *track_id);
        self.remove_recording_track_references(None, track_id);
        self.revision = self.revision.saturating_add(1);
        Ok(())
    }

    /// Moves a track to a zero-based position in the arrangement.
    ///
    /// # Errors
    /// Returns [`DomainError::UnknownTrack`] when `track_id` is not registered.
    pub fn reorder_track(
        &mut self,
        track_id: &TrackId,
        target_index: usize,
    ) -> Result<(), DomainError> {
        let index = self
            .tracks
            .iter()
            .position(|track| track.id == *track_id)
            .ok_or_else(|| DomainError::UnknownTrack(track_id.to_string()))?;
        let track = self.tracks.remove(index);
        self.tracks
            .insert(target_index.min(self.tracks.len()), track);
        self.revision = self.revision.saturating_add(1);
        Ok(())
    }

    /// Validates the structural rules for an audio clip against the tracks,
    /// without consulting any asset store.
    ///
    /// # Errors
    /// Returns [`DomainError::UnknownTrack`] when the clip's track does not
    /// exist, or [`DomainError::InvalidClip`] for a negative-equivalent or
    /// inverted source range.
    pub fn validate_audio_clip(&self, clip: &AudioClip) -> Result<(), DomainError> {
        let track = self
            .tracks
            .iter()
            .find(|track| track.id == clip.track_id)
            .ok_or_else(|| DomainError::UnknownTrack(clip.track_id.to_string()))?;
        if track.kind != TrackKind::Audio {
            return Err(DomainError::InvalidClip(format!(
                "Audio clip '{}' requires an Audio Track.",
                clip.id
            )));
        }
        if clip.source_range.end <= clip.source_range.start {
            return Err(DomainError::InvalidClip(format!(
                "Audio clip '{}' has an invalid source range.",
                clip.id
            )));
        }
        if clip.source_sample_rate == 0
            || clip.timeline_duration.frames == 0
            || clip.timeline_duration.sample_rate != clip.source_sample_rate
            || clip.fade_in.sample_rate != clip.source_sample_rate
            || clip.fade_out.sample_rate != clip.source_sample_rate
            || (!clip.loop_enabled && clip.timeline_duration.frames != clip.source_range.len())
            || (clip.loop_enabled && clip.timeline_duration.frames < clip.source_range.len())
        {
            return Err(DomainError::InvalidClip(format!(
                "Audio clip '{}' has inconsistent frame timing.",
                clip.id
            )));
        }
        Ok(())
    }

    /// Adds an audio clip after enforcing the arrangement rules, including
    /// asset existence.
    ///
    /// `asset_exists` is consulted so the rule lives in the domain rather than
    /// at the command boundary; the caller supplies the asset-store lookup.
    ///
    /// # Errors
    /// Propagates [`Arrangement::validate_audio_clip`] failures and returns
    /// [`DomainError::InvalidClip`] when the referenced asset is missing.
    pub fn add_audio_clip(
        &mut self,
        clip: AudioClip,
        asset_exists: impl Fn(&AssetId) -> bool,
    ) -> Result<(), DomainError> {
        self.validate_audio_clip(&clip)?;
        if !asset_exists(&clip.asset_id) {
            return Err(DomainError::InvalidClip(format!(
                "Audio clip '{}' references an unknown asset {}.",
                clip.id, clip.asset_id
            )));
        }
        self.audio_clips.push(clip);
        self.revision = self.revision.saturating_add(1);
        Ok(())
    }

    fn validate_midi_clip_track(&self, clip: &MidiClip) -> Result<(), DomainError> {
        clip.validate_and_normalize(self.tracks.iter().find(|track| track.id == clip.track_id))
            .map_err(DomainError::InvalidClip)
    }

    /// Adds a MIDI clip without converting its musical ticks to audio frames.
    pub fn add_midi_clip(&mut self, clip: MidiClip) -> Result<(), DomainError> {
        self.validate_midi_clip_track(&clip)?;
        self.midi_clips.push(clip);
        self.revision = self.revision.saturating_add(1);
        Ok(())
    }

    /// Inserts identity-bearing MIDI notes after validating the resulting Clip.
    ///
    /// # Errors
    ///
    /// Returns an error when the input is empty, note identities collide, or
    /// the resulting Clip violates MIDI validation rules.
    pub fn insert_midi_notes(
        &mut self,
        clip_id: &ClipId,
        notes: Vec<MidiNote>,
    ) -> Result<(), DomainError> {
        if notes.is_empty() {
            return Err(DomainError::InvalidClip(
                "no midi notes were inserted.".into(),
            ));
        }
        let index = self
            .midi_clips
            .iter()
            .position(|clip| clip.id == *clip_id)
            .ok_or_else(|| DomainError::InvalidClip(format!("midi clip '{clip_id}' not found.")))?;
        let mut candidate = self.midi_clips[index].clone();
        let mut note_ids = candidate
            .notes
            .iter()
            .map(|note| note.id.as_str())
            .collect::<std::collections::HashSet<_>>();
        if notes.iter().any(|note| !note_ids.insert(note.id.as_str())) {
            return Err(DomainError::InvalidClip(
                "midi note identities must be unique.".into(),
            ));
        }
        candidate.notes.extend(notes);
        self.validate_midi_clip_track(&candidate)?;
        self.midi_clips[index] = candidate;
        self.revision = self.revision.saturating_add(1);
        Ok(())
    }

    pub fn update_midi_clip(
        &mut self,
        clip_id: &ClipId,
        patch: MidiClipPatch,
    ) -> Result<(), DomainError> {
        let index = self
            .midi_clips
            .iter()
            .position(|clip| clip.id == *clip_id)
            .ok_or_else(|| DomainError::InvalidClip(format!("MIDI clip '{clip_id}' not found.")))?;
        let mut clip = self.midi_clips[index].clone();
        if let Some(name) = patch.name {
            clip.name = name;
        }
        if let Some(track_id) = patch.track_id {
            if track_id != clip.track_id && self.is_recording_slot_clip(&clip.id) {
                return Err(DomainError::InvalidClip(
                    "A recording Session slot clip cannot be moved to another Track; place a copy instead."
                        .into(),
                ));
            }
            clip.track_id = track_id;
        }
        if let Some(start_tick) = patch.start_tick {
            clip.start_tick = start_tick;
        }
        if let Some(duration_ticks) = patch.duration_ticks {
            clip.duration_ticks = duration_ticks;
        }
        if let Some(notes) = patch.notes {
            clip.notes = notes;
        }
        if let Some(events) = patch.events {
            clip.events = events;
        }
        if let Some(events) = patch.instrument_control_events {
            clip.instrument_control_events = events;
        }
        if let Some(muted) = patch.muted {
            clip.muted = muted;
        }
        if let Some(loop_enabled) = patch.loop_enabled {
            clip.loop_enabled = loop_enabled;
        }
        self.validate_midi_clip_track(&clip)?;
        self.midi_clips[index] = clip;
        self.revision = self.revision.saturating_add(1);
        Ok(())
    }

    /// Resizes a MIDI Clip while preserving the absolute timeline positions of
    /// all contained notes and events.
    pub fn resize_midi_clip(
        &mut self,
        clip_id: &ClipId,
        start_tick: Option<TimelineTick>,
        end_tick: Option<TimelineTick>,
    ) -> Result<(), DomainError> {
        if start_tick.is_none() && end_tick.is_none() {
            return Err(DomainError::InvalidClip(
                "MIDI clip resize requires a start or end.".into(),
            ));
        }
        let index = self
            .midi_clips
            .iter()
            .position(|clip| clip.id == *clip_id)
            .ok_or_else(|| DomainError::InvalidClip(format!("MIDI clip '{clip_id}' not found.")))?;
        let current = self.midi_clips[index].clone();
        let current_end = current
            .start_tick
            .0
            .checked_add(current.duration_ticks)
            .ok_or_else(|| DomainError::InvalidClip("MIDI clip range is too large.".into()))?;
        let next_start = start_tick.unwrap_or(current.start_tick);
        let next_end = end_tick.unwrap_or(TimelineTick(current_end));
        let next_duration = next_end
            .0
            .checked_sub(next_start.0)
            .filter(|duration| *duration > 0)
            .ok_or_else(|| {
                DomainError::InvalidClip("MIDI clip resize must have a positive range.".into())
            })?;

        let old_start = current.start_tick;
        let mut candidate = current;
        candidate.start_tick = next_start;
        candidate.duration_ticks = next_duration;
        for note in &mut candidate.notes {
            let absolute_start = old_start.0.checked_add(note.start_tick.0).ok_or_else(|| {
                DomainError::InvalidClip("MIDI note position is too large.".into())
            })?;
            let relative_start = absolute_start.checked_sub(next_start.0).ok_or_else(|| {
                DomainError::InvalidClip(
                    "MIDI clip resize would move a note before the Clip.".into(),
                )
            })?;
            let relative_end = relative_start
                .checked_add(note.duration_ticks)
                .ok_or_else(|| DomainError::InvalidClip("MIDI note range is too large.".into()))?;
            if relative_start >= next_duration || relative_end > next_duration {
                return Err(DomainError::InvalidClip(
                    "MIDI clip resize would cut a note.".into(),
                ));
            }
            note.start_tick = TimelineTick(relative_start);
        }
        for event in &mut candidate.events {
            let absolute_tick = old_start.0.checked_add(event.tick.0).ok_or_else(|| {
                DomainError::InvalidClip("MIDI event position is too large.".into())
            })?;
            let relative_tick = absolute_tick.checked_sub(next_start.0).ok_or_else(|| {
                DomainError::InvalidClip(
                    "MIDI clip resize would move an event before the Clip.".into(),
                )
            })?;
            if relative_tick >= next_duration {
                return Err(DomainError::InvalidClip(
                    "MIDI clip resize would cut an event.".into(),
                ));
            }
            event.tick = TimelineTick(relative_tick);
        }
        self.validate_midi_clip_track(&candidate)?;
        self.midi_clips[index] = candidate;
        self.revision = self.revision.saturating_add(1);
        Ok(())
    }

    pub fn move_midi_clips(&mut self, moves: Vec<MidiClipMove>) -> Result<(), DomainError> {
        if moves.is_empty() {
            return Err(DomainError::InvalidClip("No MIDI clips were moved.".into()));
        }
        for movement in &moves {
            let clip = self
                .midi_clips
                .iter()
                .find(|clip| clip.id == movement.clip_id)
                .ok_or_else(|| {
                    DomainError::InvalidClip(format!("MIDI clip '{}' not found.", movement.clip_id))
                })?;
            let track = self
                .tracks
                .iter()
                .find(|track| track.id == movement.track_id)
                .ok_or_else(|| DomainError::UnknownTrack(movement.track_id.to_string()))?;
            if track.kind != TrackKind::Instrument {
                return Err(DomainError::InvalidClip(format!(
                    "MIDI clip '{}' requires an Instrument Track.",
                    clip.id
                )));
            }
            if movement.track_id != clip.track_id && self.is_recording_slot_clip(&clip.id) {
                return Err(DomainError::InvalidClip(
                    "A recording Session slot clip cannot be moved to another Track; place a copy instead."
                        .into(),
                ));
            }
        }
        for movement in moves {
            if let Some(clip) = self
                .midi_clips
                .iter_mut()
                .find(|clip| clip.id == movement.clip_id)
            {
                clip.start_tick = movement.start_tick;
                clip.track_id = movement.track_id;
            }
        }
        self.revision = self.revision.saturating_add(1);
        Ok(())
    }

    pub fn trim_midi_clip(
        &mut self,
        clip_id: &ClipId,
        start_tick: TimelineTick,
        duration_ticks: u64,
    ) -> Result<(), DomainError> {
        let index = self
            .midi_clips
            .iter()
            .position(|clip| clip.id == *clip_id)
            .ok_or_else(|| DomainError::InvalidClip(format!("MIDI clip '{clip_id}' not found.")))?;
        let mut clip = self.midi_clips[index].clone();
        if duration_ticks == 0 {
            return Err(DomainError::InvalidClip(
                "MIDI trim duration must be positive.".into(),
            ));
        }
        let relative_start = start_tick.0.saturating_sub(clip.start_tick.0);
        let relative_end = relative_start
            .checked_add(duration_ticks)
            .ok_or_else(|| DomainError::InvalidClip("MIDI trim range is too large.".into()))?;
        clip.start_tick = start_tick;
        clip.duration_ticks = duration_ticks;
        clip.notes.retain(|note| {
            note.start_tick
                .0
                .checked_add(note.duration_ticks)
                .is_some_and(|end| note.start_tick.0 < relative_end && end > relative_start)
        });
        clip.events
            .retain(|event| event.tick.0 >= relative_start && event.tick.0 < relative_end);
        clip.instrument_control_events
            .retain(|event| event.tick.0 >= relative_start && event.tick.0 <= relative_end);
        for note in &mut clip.notes {
            note.start_tick = TimelineTick(note.start_tick.0.saturating_sub(relative_start));
            note.duration_ticks = note
                .duration_ticks
                .min(duration_ticks.saturating_sub(note.start_tick.0))
                .max(1);
        }
        for event in &mut clip.events {
            event.tick = TimelineTick(event.tick.0.saturating_sub(relative_start));
        }
        for event in &mut clip.instrument_control_events {
            event.tick = TimelineTick(event.tick.0 - relative_start);
        }
        self.validate_midi_clip_track(&clip)?;
        self.midi_clips[index] = clip;
        self.revision = self.revision.saturating_add(1);
        Ok(())
    }

    /// Joins adjacent MIDI clips while preserving their performance events.
    ///
    /// # Errors
    /// Returns an error if the clips cannot form one valid performance.
    pub(crate) fn merge_midi_clips(
        &mut self,
        first_id: &ClipId,
        second_id: &ClipId,
    ) -> Result<(), DomainError> {
        let find = |id: &ClipId| {
            self.midi_clips
                .iter()
                .find(|clip| clip.id == *id)
                .cloned()
                .ok_or_else(|| DomainError::InvalidClip(format!("midi clip '{id}' not found.")))
        };
        let mut merged = find(first_id)?;
        let second = find(second_id)?;
        if first_id == second_id
            || merged.track_id != second.track_id
            || merged.start_tick.0.checked_add(merged.duration_ticks) != Some(second.start_tick.0)
            || merged.muted != second.muted
            || merged.loop_enabled
            || second.loop_enabled
            || self.is_recording_slot_clip(first_id)
            || self.is_recording_slot_clip(second_id)
        {
            return Err(DomainError::InvalidClip("midi clips must be adjacent, non-looping performances on the same track with matching mute state; recording slots must be copied before merging.".into()));
        }
        let offset = merged.duration_ticks;
        merged.duration_ticks = offset
            .checked_add(second.duration_ticks)
            .ok_or_else(|| DomainError::InvalidClip("midi clip range is too large.".into()))?;
        let mut note_ids = merged
            .notes
            .iter()
            .map(|note| note.id.clone())
            .collect::<std::collections::HashSet<_>>();
        let mut event_ids = merged
            .events
            .iter()
            .map(|event| event.id.clone())
            .collect::<std::collections::HashSet<_>>();
        let mut control_ids = merged
            .instrument_control_events
            .iter()
            .map(|event| event.id.clone())
            .collect::<std::collections::HashSet<_>>();
        for mut note in second.notes {
            if !note_ids.insert(note.id.clone()) {
                note.id = format!("note:{}", uuid::Uuid::now_v7());
            }
            note.start_tick.0 =
                note.start_tick.0.checked_add(offset).ok_or_else(|| {
                    DomainError::InvalidClip("midi note range is too large.".into())
                })?;
            merged.notes.push(note);
        }
        for mut event in second.events {
            if !event_ids.insert(event.id.clone()) {
                event.id = format!("event:{}", uuid::Uuid::now_v7());
            }
            event.tick.0 =
                event.tick.0.checked_add(offset).ok_or_else(|| {
                    DomainError::InvalidClip("midi event range is too large.".into())
                })?;
            merged.events.push(event);
        }
        let boundary_order = merged
            .instrument_control_events
            .iter()
            .filter(|event| event.tick.0 == offset)
            .map(|event| event.source_order)
            .max();
        for mut event in second.instrument_control_events {
            if let Some(order) = boundary_order.filter(|_| event.tick.0 == 0) {
                event.source_order = order
                    .checked_add(1)
                    .and_then(|base| base.checked_add(event.source_order))
                    .ok_or_else(|| {
                        DomainError::InvalidClip("instrument event order is too large.".into())
                    })?;
            }
            if !control_ids.insert(event.id.clone()) {
                event.id = format!("instrument-event:{}", uuid::Uuid::now_v7());
            }
            event.tick.0 = event.tick.0.checked_add(offset).ok_or_else(|| {
                DomainError::InvalidClip("instrument event range is too large.".into())
            })?;
            merged.instrument_control_events.push(event);
        }
        merged
            .validate_and_normalize(self.tracks.iter().find(|track| track.id == merged.track_id))
            .map_err(DomainError::InvalidClip)?;
        self.remove_timeline_clips(&[], std::slice::from_ref(second_id))?;
        let first = self
            .midi_clips
            .iter_mut()
            .find(|clip| clip.id == *first_id)
            .expect("the first clip is retained when removing the second clip");
        *first = merged;
        Ok(())
    }

    pub fn split_midi_clip(
        &mut self,
        clip_id: &ClipId,
        split_tick: TimelineTick,
        right_id: ClipId,
    ) -> Result<(), DomainError> {
        if self.midi_clips.iter().any(|clip| clip.id == right_id) {
            return Err(DomainError::InvalidClip(format!(
                "MIDI clip id already exists: {right_id}"
            )));
        }
        let index = self
            .midi_clips
            .iter()
            .position(|clip| clip.id == *clip_id)
            .ok_or_else(|| DomainError::InvalidClip(format!("MIDI clip '{clip_id}' not found.")))?;
        let source = self.midi_clips[index].clone();
        let relative = split_tick
            .0
            .checked_sub(source.start_tick.0)
            .ok_or_else(|| {
                DomainError::InvalidClip("MIDI split must be inside the clip.".into())
            })?;
        if relative == 0 || relative >= source.duration_ticks {
            return Err(DomainError::InvalidClip(
                "MIDI split must be inside the clip.".into(),
            ));
        }
        let mut left = source.clone();
        left.duration_ticks = relative;
        left.notes.retain(|note| note.start_tick.0 < relative);
        left.events.retain(|event| event.tick.0 < relative);
        left.instrument_control_events
            .retain(|event| event.tick.0 < relative);
        for note in &mut left.notes {
            note.duration_ticks = note.duration_ticks.min(relative - note.start_tick.0).max(1);
        }
        let mut right = source;
        right.id = right_id;
        right.start_tick = split_tick;
        right.duration_ticks -= relative;
        right.notes.retain(|note| note.start_tick.0 >= relative);
        for note in &mut right.notes {
            note.start_tick = TimelineTick(note.start_tick.0 - relative);
            note.duration_ticks = note
                .duration_ticks
                .min(right.duration_ticks - note.start_tick.0)
                .max(1);
        }
        right.events.retain(|event| event.tick.0 >= relative);
        right
            .instrument_control_events
            .retain(|event| event.tick.0 >= relative);
        for event in &mut right.instrument_control_events {
            event.tick = TimelineTick(event.tick.0 - relative);
        }
        for event in &mut right.events {
            event.tick = TimelineTick(event.tick.0 - relative);
        }
        self.validate_midi_clip_track(&left)?;
        self.validate_midi_clip_track(&right)?;
        self.midi_clips[index] = left;
        self.midi_clips.insert(index + 1, right);
        self.revision = self.revision.saturating_add(1);
        Ok(())
    }

    pub fn duplicate_midi_clip(&mut self, clip_id: &ClipId, id: ClipId) -> Result<(), DomainError> {
        if self.audio_clips.iter().any(|clip| clip.id == id)
            || self.midi_clips.iter().any(|clip| clip.id == id)
        {
            return Err(DomainError::InvalidClip(format!(
                "Timeline clip id already exists: {id}"
            )));
        }
        let mut copy = self
            .midi_clips
            .iter()
            .find(|clip| clip.id == *clip_id)
            .cloned()
            .ok_or_else(|| DomainError::InvalidClip(format!("MIDI clip '{clip_id}' not found.")))?;
        copy.id = id;
        copy.name = format!("{} copy", copy.name);
        copy.start_tick = TimelineTick(
            copy.start_tick
                .0
                .checked_add(copy.duration_ticks)
                .ok_or_else(|| DomainError::InvalidClip("MIDI clip range is too large.".into()))?,
        );
        self.midi_clips.push(copy);
        self.revision = self.revision.saturating_add(1);
        Ok(())
    }

    /// Snaps selected note starts to the Arrangement grid, bounded by the clip start.
    ///
    /// # Errors
    ///
    /// Returns an error for a zero grid, an unknown clip, arithmetic overflow,
    /// or note positions that cannot fit inside the clip.
    pub fn quantize_midi_notes(
        &mut self,
        clip_id: &ClipId,
        note_ids: &[String],
        grid_ticks: u64,
    ) -> Result<(), DomainError> {
        if grid_ticks == 0 {
            return Err(DomainError::InvalidClip(
                "MIDI quantize grid must be positive.".into(),
            ));
        }
        let index = self
            .midi_clips
            .iter()
            .position(|clip| clip.id == *clip_id)
            .ok_or_else(|| DomainError::InvalidClip(format!("MIDI clip '{clip_id}' not found.")))?;
        let mut candidate = self.midi_clips[index].clone();
        for note in &mut candidate.notes {
            if note_ids.iter().any(|id| id == &note.id) {
                let rounded_units = note
                    .start_tick
                    .0
                    .checked_add(candidate.start_tick.0)
                    .and_then(|tick| tick.checked_add(grid_ticks / 2))
                    .ok_or_else(|| DomainError::InvalidClip("MIDI quantize overflowed.".into()))?
                    / grid_ticks;
                let rounded = rounded_units
                    .checked_mul(grid_ticks)
                    .ok_or_else(|| DomainError::InvalidClip("MIDI quantize overflowed.".into()))?;
                note.start_tick = TimelineTick(rounded.saturating_sub(candidate.start_tick.0));
            }
        }
        self.validate_midi_clip_track(&candidate)?;
        self.midi_clips[index] = candidate;
        self.revision = self.revision.saturating_add(1);
        Ok(())
    }

    /// Duplicates selected MIDI notes within one Clip.
    ///
    /// # Errors
    ///
    /// Returns an error when the selection is empty, contains duplicate or
    /// missing Note IDs, or the Clip is unknown.
    pub fn duplicate_midi_notes(
        &mut self,
        clip_id: &ClipId,
        note_ids: &[String],
        offset_ticks: u64,
    ) -> Result<Vec<String>, DomainError> {
        if note_ids.is_empty() {
            return Err(DomainError::InvalidClip(
                "no midi notes were selected.".into(),
            ));
        }
        let index = self
            .midi_clips
            .iter()
            .position(|clip| clip.id == *clip_id)
            .ok_or_else(|| DomainError::InvalidClip(format!("MIDI clip '{clip_id}' not found.")))?;
        let clip = self.midi_clips[index].clone();
        let mut selected_ids = std::collections::HashSet::with_capacity(note_ids.len());
        if note_ids
            .iter()
            .any(|note_id| !selected_ids.insert(note_id.as_str()))
        {
            return Err(DomainError::InvalidClip(
                "duplicate midi note ids were selected.".into(),
            ));
        }
        if note_ids
            .iter()
            .any(|note_id| !clip.notes.iter().any(|note| note.id == *note_id))
        {
            return Err(DomainError::InvalidClip(
                "one or more midi notes were not found.".into(),
            ));
        }
        let selected = clip
            .notes
            .iter()
            .filter(|note| note_ids.iter().any(|id| id == &note.id))
            .cloned()
            .collect::<Vec<_>>();
        let mut candidate = clip;
        let mut created_ids = Vec::with_capacity(selected.len());
        for (index, mut note) in selected.into_iter().enumerate() {
            note.id = format!("note:duplicate:{}:{index}", self.revision);
            created_ids.push(note.id.clone());
            note.start_tick =
                TimelineTick(note.start_tick.0.checked_add(offset_ticks).ok_or_else(|| {
                    DomainError::InvalidClip("MIDI duplicate overflowed.".into())
                })?);
            candidate.notes.push(note);
        }
        self.validate_midi_clip_track(&candidate)?;
        self.midi_clips[index] = candidate;
        self.revision = self.revision.saturating_add(1);
        Ok(created_ids)
    }

    /// Removes multiple MIDI notes as one domain edit.
    ///
    /// # Errors
    ///
    /// Returns an error when the selection is empty, the Clip is unknown, or
    /// any selected Note ID is missing.
    pub fn remove_midi_notes(
        &mut self,
        clip_id: &ClipId,
        note_ids: &[String],
    ) -> Result<(), DomainError> {
        if note_ids.is_empty() {
            return Err(DomainError::InvalidClip(
                "no midi notes were selected.".into(),
            ));
        }
        let clip = self
            .midi_clips
            .iter_mut()
            .find(|clip| clip.id == *clip_id)
            .ok_or_else(|| DomainError::InvalidClip(format!("midi clip '{clip_id}' not found.")))?;
        if note_ids
            .iter()
            .any(|id| !clip.notes.iter().any(|note| note.id == *id))
        {
            return Err(DomainError::InvalidClip(
                "one or more midi notes were not found.".into(),
            ));
        }
        clip.notes
            .retain(|note| !note_ids.iter().any(|id| id == &note.id));
        self.revision = self.revision.saturating_add(1);
        Ok(())
    }

    /// Removes every note from a MIDI Clip while preserving its arrangement
    /// properties and non-note MIDI events.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError::InvalidClip`] when the Clip is unknown.
    pub fn clear_midi_notes(&mut self, clip_id: &ClipId) -> Result<(), DomainError> {
        let clip = self
            .midi_clips
            .iter_mut()
            .find(|clip| clip.id == *clip_id)
            .ok_or_else(|| DomainError::InvalidClip(format!("midi clip '{clip_id}' not found.")))?;
        clip.notes.clear();
        self.revision = self.revision.saturating_add(1);
        Ok(())
    }

    /// Applies a partial update to an existing audio clip and normalizes the
    /// resulting values through the canonical domain rules (track existence,
    /// source range, gain/pan/fade clamps).
    ///
    /// The clip is identified by `clip_id`; missing fields on `patch` keep the
    /// clip's current value. Asset references are not changed here, so no
    /// asset-store lookup is needed.
    ///
    /// # Errors
    /// Returns [`DomainError::InvalidClip`] when the clip cannot be found, the
    /// target track is missing, the source range becomes inverted, or the
    /// clip's required identity fields end up empty.
    pub fn update_audio_clip(
        &mut self,
        clip_id: &ClipId,
        patch: AudioClipPatch,
    ) -> Result<(), DomainError> {
        let index = self
            .audio_clips
            .iter()
            .position(|clip| clip.id == *clip_id)
            .ok_or_else(|| {
                DomainError::InvalidClip(format!("Audio clip '{clip_id}' not found."))
            })?;
        // Take the clip out of the slice so we can mutate it while still
        // consulting `self.tracks` for the track existence rule.
        let mut clip = self.audio_clips[index].clone();
        if let Some(name) = patch.name {
            clip.name = name;
        }
        if let Some(track_id) = patch.track_id {
            if track_id != clip.track_id && self.is_recording_slot_clip(&clip.id) {
                return Err(DomainError::InvalidClip(
                    "A recording Session slot clip cannot be moved to another Track; place a copy instead."
                        .into(),
                ));
            }
            clip.track_id = track_id;
        }
        if let Some(start_tick) = patch.start_tick {
            clip.start_tick = start_tick;
        }
        if let Some(timeline_duration) = patch.timeline_duration {
            clip.timeline_duration = timeline_duration;
        }
        if let Some(source_range) = patch.source_range {
            clip.source_range = source_range;
        }
        if let Some(gain_db) = patch.gain_db {
            clip.gain_db = gain_db;
        }
        if let Some(pan) = patch.pan {
            clip.pan = pan;
        }
        if let Some(fade_in) = patch.fade_in {
            clip.fade_in = fade_in;
        }
        if let Some(fade_out) = patch.fade_out {
            clip.fade_out = fade_out;
        }
        if let Some(fade_shape) = patch.fade_shape {
            clip.fade_shape = fade_shape;
        }
        if let Some(loop_enabled) = patch.loop_enabled {
            clip.loop_enabled = loop_enabled;
        }
        if let Some(muted) = patch.muted {
            clip.muted = muted;
        }
        if clip.id.as_str().trim().is_empty()
            || clip.name.trim().is_empty()
            || clip.track_id.as_str().trim().is_empty()
            || clip.asset_id.as_str().trim().is_empty()
        {
            return Err(DomainError::InvalidClip(format!(
                "Audio clip '{}' requires non-empty id, name, track and asset id.",
                clip.id
            )));
        }
        clip.id
            .validate()
            .map_err(|error| DomainError::InvalidClip(error.to_string()))?;
        clip.track_id
            .validate()
            .map_err(|error| DomainError::InvalidClip(error.to_string()))?;
        if clip.timeline_duration.frames == 0 {
            return Err(DomainError::InvalidClip(format!(
                "Audio clip '{}' must have a positive duration.",
                clip.id
            )));
        }
        clip.normalize_fields();
        self.validate_audio_clip(&clip)?;
        self.audio_clips[index] = clip;
        self.revision = self.revision.saturating_add(1);
        Ok(())
    }

    /// Removes Audio and MIDI clips as one typed timeline edit.
    pub fn remove_timeline_clips(
        &mut self,
        audio_clip_ids: &[ClipId],
        midi_clip_ids: &[ClipId],
    ) -> Result<(), DomainError> {
        if audio_clip_ids.is_empty() && midi_clip_ids.is_empty() {
            return Err(DomainError::InvalidClip(
                "No timeline clips were selected.".into(),
            ));
        }
        if audio_clip_ids
            .iter()
            .any(|id| !self.audio_clips.iter().any(|clip| clip.id == *id))
            || midi_clip_ids
                .iter()
                .any(|id| !self.midi_clips.iter().any(|clip| clip.id == *id))
        {
            return Err(DomainError::InvalidClip(
                "One or more selected timeline clips were not found.".into(),
            ));
        }
        self.audio_clips
            .retain(|clip| !audio_clip_ids.iter().any(|id| id == &clip.id));
        self.midi_clips
            .retain(|clip| !midi_clip_ids.iter().any(|id| id == &clip.id));
        let removed_slot_tracks = self
            .recording_sessions
            .iter()
            .flat_map(|session| {
                session.track_slots.iter().filter_map(|slot| {
                    (audio_clip_ids.iter().any(|id| id == &slot.timeline_clip_id)
                        || midi_clip_ids.iter().any(|id| id == &slot.timeline_clip_id))
                    .then_some((session.id.clone(), slot.track_id.clone()))
                })
            })
            .collect::<Vec<_>>();
        for (session_id, track_id) in removed_slot_tracks {
            self.remove_recording_track_references(Some(&session_id), &track_id);
        }
        self.revision = self.revision.saturating_add(1);
        Ok(())
    }

    /// Pastes typed Audio and MIDI clip selections at one musical anchor.
    pub fn paste_timeline_clips(
        &mut self,
        audio_clip_ids: &[ClipId],
        midi_clip_ids: &[ClipId],
        audio_ids: &[ClipId],
        midi_ids: &[ClipId],
        start_tick: TimelineTick,
    ) -> Result<(), DomainError> {
        if audio_clip_ids.len() != audio_ids.len()
            || midi_clip_ids.len() != midi_ids.len()
            || (audio_clip_ids.is_empty() && midi_clip_ids.is_empty())
        {
            return Err(DomainError::InvalidClip(
                "Clipboard selection is invalid.".into(),
            ));
        }
        let audio_sources = audio_clip_ids
            .iter()
            .map(|id| {
                self.audio_clips
                    .iter()
                    .find(|clip| clip.id == *id)
                    .cloned()
                    .ok_or_else(|| {
                        DomainError::InvalidClip(format!("Audio clip '{id}' not found."))
                    })
            })
            .collect::<Result<Vec<_>, _>>()?;
        let midi_sources = midi_clip_ids
            .iter()
            .map(|id| {
                self.midi_clips
                    .iter()
                    .find(|clip| clip.id == *id)
                    .cloned()
                    .ok_or_else(|| DomainError::InvalidClip(format!("MIDI clip '{id}' not found.")))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let anchor = audio_sources
            .iter()
            .map(|clip| clip.start_tick.0)
            .chain(midi_sources.iter().map(|clip| clip.start_tick.0))
            .min()
            .unwrap_or(start_tick.0);
        let mut copies = Vec::with_capacity(audio_sources.len());
        for (mut copy, id) in audio_sources.into_iter().zip(audio_ids) {
            if self.audio_clips.iter().any(|clip| clip.id == *id)
                || self.midi_clips.iter().any(|clip| clip.id == *id)
                || copies.iter().any(|clip: &AudioClip| clip.id == *id)
            {
                return Err(DomainError::InvalidClip(format!(
                    "Timeline clip id already exists: {id}"
                )));
            }
            copy.id = id.clone();
            copy.name = format!("{} copy", copy.name);
            let offset =
                copy.start_tick.0.checked_sub(anchor).ok_or_else(|| {
                    DomainError::InvalidClip("Clipboard range is invalid.".into())
                })?;
            copy.start_tick = TimelineTick(start_tick.0.checked_add(offset).ok_or_else(|| {
                DomainError::InvalidClip("Pasted Clip range is too large.".into())
            })?);
            copies.push(copy);
        }
        let mut midi_copies = Vec::with_capacity(midi_sources.len());
        for (mut copy, id) in midi_sources.into_iter().zip(midi_ids) {
            if self.audio_clips.iter().any(|clip| clip.id == *id)
                || self.midi_clips.iter().any(|clip| clip.id == *id)
                || copies.iter().any(|clip| clip.id == *id)
                || midi_copies.iter().any(|clip: &MidiClip| clip.id == *id)
            {
                return Err(DomainError::InvalidClip(format!(
                    "Timeline clip id already exists: {id}"
                )));
            }
            copy.id = id.clone();
            copy.name = format!("{} copy", copy.name);
            let offset =
                copy.start_tick.0.checked_sub(anchor).ok_or_else(|| {
                    DomainError::InvalidClip("Clipboard range is invalid.".into())
                })?;
            copy.start_tick = TimelineTick(start_tick.0.checked_add(offset).ok_or_else(|| {
                DomainError::InvalidClip("Pasted Clip range is too large.".into())
            })?);
            midi_copies.push(copy);
        }
        self.audio_clips.extend(copies);
        self.midi_clips.extend(midi_copies);
        self.revision = self.revision.saturating_add(1);
        Ok(())
    }

    pub fn trim_audio_clip(
        &mut self,
        clip_id: &ClipId,
        start_tick: TimelineTick,
        source_range: FrameRange,
        source_frames: u64,
    ) -> Result<(), DomainError> {
        if source_range.end > source_frames || source_range.end <= source_range.start {
            return Err(DomainError::InvalidClip(
                "Trim range must stay inside the source Asset.".into(),
            ));
        }
        let clip = self
            .audio_clips
            .iter_mut()
            .find(|clip| clip.id == *clip_id)
            .ok_or_else(|| {
                DomainError::InvalidClip(format!("Audio clip '{clip_id}' not found."))
            })?;
        if clip.loop_enabled {
            return Err(DomainError::InvalidClip(
                "Disable Clip Loop before trimming the source range.".into(),
            ));
        }
        clip.start_tick = start_tick;
        clip.source_range = source_range;
        clip.timeline_duration.frames = source_range.len();
        clip.fade_in.frames = clip.fade_in.frames.min(clip.timeline_duration.frames);
        clip.fade_out.frames = clip.fade_out.frames.min(clip.timeline_duration.frames);
        self.revision = self.revision.saturating_add(1);
        Ok(())
    }

    /// Joins contiguous source ranges without changing their audible mix.
    pub(crate) fn merge_audio_clips(
        &mut self,
        first_id: &ClipId,
        second_id: &ClipId,
    ) -> Result<(), DomainError> {
        let find = |id: &ClipId| {
            self.audio_clips
                .iter()
                .find(|clip| clip.id == *id)
                .cloned()
                .ok_or_else(|| DomainError::InvalidClip(format!("audio clip '{id}' not found")))
        };
        let mut merged = find(first_id)?;
        let second = find(second_id)?;
        self.validate_audio_clip(&merged)?;
        self.validate_audio_clip(&second)?;
        if first_id == second_id
            || merged.track_id != second.track_id
            || merged.asset_id != second.asset_id
            || merged.source_sample_rate != second.source_sample_rate
            || merged.source_range.end != second.source_range.start
            || merged.start_tick.0.checked_add(
                self.timebase
                    .duration_to_ticks(merged.start_tick, merged.timeline_duration),
            ) != Some(second.start_tick.0)
            || merged.loop_enabled
            || second.loop_enabled
            || merged.gain_db != second.gain_db
            || merged.pan != second.pan
            || merged.muted != second.muted
            || merged.fade_shape != second.fade_shape
            || merged.fade_out.frames != 0
            || second.fade_in.frames != 0
            || merged.recording_take_id != second.recording_take_id
            || merged.take_variant != second.take_variant
            || self.is_recording_slot_clip(first_id)
            || self.is_recording_slot_clip(second_id)
        {
            return Err(DomainError::InvalidClip("audio clips must have contiguous source and timeline ranges, matching mix and take settings, and no loops or internal fades; recording slots must be copied before merging".into()));
        }
        merged.source_range.end = second.source_range.end;
        merged.timeline_duration.frames = merged.source_range.len();
        merged.fade_out = second.fade_out;
        self.validate_audio_clip(&merged)?;
        self.audio_clips.retain(|clip| clip.id != *second_id);
        *self
            .audio_clips
            .iter_mut()
            .find(|clip| clip.id == *first_id)
            .unwrap() = merged;
        self.revision = self.revision.saturating_add(1);
        Ok(())
    }

    pub fn split_audio_clip(
        &mut self,
        clip_id: &ClipId,
        split_tick: TimelineTick,
        right_id: ClipId,
    ) -> Result<(), DomainError> {
        if self.audio_clips.iter().any(|clip| clip.id == right_id) {
            return Err(DomainError::InvalidClip(format!(
                "Audio clip id already exists: {right_id}"
            )));
        }
        let index = self
            .audio_clips
            .iter()
            .position(|clip| clip.id == *clip_id)
            .ok_or_else(|| {
                DomainError::InvalidClip(format!("Audio clip '{clip_id}' not found."))
            })?;
        let mut left = self.audio_clips[index].clone();
        if left.loop_enabled {
            return Err(DomainError::InvalidClip(
                "Disable Clip Loop before splitting the clip.".into(),
            ));
        }
        if split_tick <= left.start_tick {
            return Err(DomainError::InvalidClip(
                "Split must be inside the clip.".into(),
            ));
        }
        let frame_offset = self.timebase.ticks_to_frames_between(
            left.start_tick.0,
            split_tick.0,
            left.source_sample_rate,
        );
        if frame_offset == 0 || frame_offset >= left.timeline_duration.frames {
            return Err(DomainError::InvalidClip(
                "Split must leave audio on both sides.".into(),
            ));
        }
        let mut right = left.clone();
        left.source_range.end = left.source_range.start + frame_offset;
        left.timeline_duration.frames = frame_offset;
        left.fade_out.frames = 0;
        left.fade_in.frames = left.fade_in.frames.min(frame_offset);
        right.id = right_id;
        right.name = format!("{} split", right.name);
        right.start_tick = split_tick;
        right.source_range.start += frame_offset;
        right.timeline_duration.frames -= frame_offset;
        right.fade_in.frames = 0;
        right.fade_out.frames = right.fade_out.frames.min(right.timeline_duration.frames);
        self.audio_clips[index] = left;
        self.audio_clips.insert(index + 1, right);
        self.revision = self.revision.saturating_add(1);
        Ok(())
    }

    pub fn duplicate_audio_clip(
        &mut self,
        clip_id: &ClipId,
        duplicate_id: ClipId,
    ) -> Result<(), DomainError> {
        if self.audio_clips.iter().any(|clip| clip.id == duplicate_id) {
            return Err(DomainError::InvalidClip(format!(
                "Audio clip id already exists: {duplicate_id}"
            )));
        }
        let mut duplicate = self
            .audio_clips
            .iter()
            .find(|clip| clip.id == *clip_id)
            .cloned()
            .ok_or_else(|| {
                DomainError::InvalidClip(format!("Audio clip '{clip_id}' not found."))
            })?;
        duplicate.id = duplicate_id;
        duplicate.name = format!("{} copy", duplicate.name);
        duplicate.start_tick = TimelineTick(
            duplicate.start_tick.0.saturating_add(
                self.timebase
                    .duration_to_ticks(duplicate.start_tick, duplicate.timeline_duration),
            ),
        );
        self.audio_clips.push(duplicate);
        self.revision = self.revision.saturating_add(1);
        Ok(())
    }

    /// Moves a selection as one edit so relative timing and revision stay coherent.
    pub fn move_audio_clips(&mut self, moves: Vec<AudioClipMove>) -> Result<(), DomainError> {
        if moves.is_empty() {
            return Err(DomainError::InvalidClip(
                "No clips were selected to move.".into(),
            ));
        }
        let mut next = self.audio_clips.clone();
        for movement in moves {
            let clip = next
                .iter_mut()
                .find(|clip| clip.id == movement.clip_id)
                .ok_or_else(|| {
                    DomainError::InvalidClip(format!(
                        "Audio clip '{}' not found.",
                        movement.clip_id
                    ))
                })?;
            if movement.track_id != clip.track_id && self.is_recording_slot_clip(&clip.id) {
                return Err(DomainError::InvalidClip(
                    "A recording Session slot clip cannot be moved to another Track; place a copy instead."
                        .into(),
                ));
            }
            clip.start_tick = movement.start_tick;
            clip.track_id = movement.track_id;
        }
        for clip in &next {
            self.validate_audio_clip(clip)?;
        }
        self.audio_clips = next;
        self.revision = self.revision.saturating_add(1);
        Ok(())
    }

    fn is_recording_slot_clip(&self, clip_id: &ClipId) -> bool {
        self.recording_sessions.iter().any(|session| {
            session
                .track_slots
                .iter()
                .any(|slot| slot.timeline_clip_id == *clip_id)
        })
    }

    /// Removes recording metadata owned by a track. The source assets remain
    /// registered: this only removes canonical arrangement references.
    fn remove_recording_track_references(
        &mut self,
        session_id: Option<&RecordingSessionId>,
        track_id: &TrackId,
    ) {
        let stable_slot_clip_ids = self
            .recording_sessions
            .iter()
            .filter(|recording| session_id.is_none_or(|id| recording.id == *id))
            .flat_map(|recording| {
                recording
                    .track_slots
                    .iter()
                    .filter(|slot| slot.track_id == *track_id)
                    .map(|slot| slot.timeline_clip_id.clone())
            })
            .collect::<std::collections::HashSet<_>>();
        let removed_take_ids = self
            .takes
            .iter()
            .filter(|take| {
                take.track_id == *track_id && session_id.is_none_or(|id| take.session_id == *id)
            })
            .map(|take| take.id.clone())
            .collect::<std::collections::HashSet<_>>();
        if !removed_take_ids.is_empty() {
            self.takes
                .retain(|take| !removed_take_ids.contains(&take.id));
            for clip in &mut self.audio_clips {
                if clip
                    .recording_take_id
                    .as_ref()
                    .is_some_and(|id| removed_take_ids.contains(id))
                    && !stable_slot_clip_ids.contains(&clip.id)
                {
                    clip.recording_take_id = None;
                }
            }
            for clip in &mut self.midi_clips {
                if clip
                    .recording_take_id
                    .as_ref()
                    .is_some_and(|id| removed_take_ids.contains(id))
                    && !stable_slot_clip_ids.contains(&clip.id)
                {
                    clip.recording_take_id = None;
                }
            }
            self.recording_passes.iter_mut().for_each(|pass| {
                pass.track_take_ids
                    .retain(|id| !removed_take_ids.contains(id));
            });
        }
        let removed_pass_ids = self
            .recording_passes
            .iter()
            .filter(|pass| !removed_take_ids.is_empty() && pass.track_take_ids.is_empty())
            .map(|pass| pass.id.clone())
            .collect::<std::collections::HashSet<_>>();
        self.recording_passes
            .retain(|pass| !removed_pass_ids.contains(&pass.id));
        self.recording_sessions.iter_mut().for_each(|recording| {
            if session_id.is_none_or(|id| recording.id == *id) {
                recording
                    .track_slots
                    .retain(|slot| slot.track_id != *track_id);
            }
            recording
                .pass_ids
                .retain(|id| !removed_pass_ids.contains(id));
        });
        self.recording_sessions.retain(|recording| {
            !(recording.track_slots.is_empty() && recording.pass_ids.is_empty())
        });
    }

    /// Applies an explicit equal-power crossfade to two overlapping clips.
    pub fn crossfade_audio_clips(
        &mut self,
        first_id: &ClipId,
        second_id: &ClipId,
    ) -> Result<(), DomainError> {
        if first_id == second_id {
            return Err(DomainError::InvalidClip(
                "Crossfade requires two different clips.".into(),
            ));
        }
        let first_index = self
            .audio_clips
            .iter()
            .position(|clip| clip.id == *first_id)
            .ok_or_else(|| {
                DomainError::InvalidClip(format!("Audio clip '{first_id}' not found."))
            })?;
        let second_index = self
            .audio_clips
            .iter()
            .position(|clip| clip.id == *second_id)
            .ok_or_else(|| {
                DomainError::InvalidClip(format!("Audio clip '{second_id}' not found."))
            })?;
        let first = &self.audio_clips[first_index];
        let second = &self.audio_clips[second_index];
        if first.track_id != second.track_id {
            return Err(DomainError::InvalidClip(
                "Crossfade clips must be on the same track.".into(),
            ));
        }
        let first_end = first.start_tick.0.saturating_add(
            self.timebase
                .duration_to_ticks(first.start_tick, first.timeline_duration),
        );
        let second_end = second.start_tick.0.saturating_add(
            self.timebase
                .duration_to_ticks(second.start_tick, second.timeline_duration),
        );
        let overlap_start = first.start_tick.0.max(second.start_tick.0);
        let overlap_end = first_end.min(second_end);
        if overlap_end <= overlap_start {
            return Err(DomainError::InvalidClip(
                "Crossfade clips must overlap in time.".into(),
            ));
        }
        let (left_index, right_index) = if first.start_tick <= second.start_tick {
            (first_index, second_index)
        } else {
            (second_index, first_index)
        };
        let left_rate = self.audio_clips[left_index].source_sample_rate;
        let right_rate = self.audio_clips[right_index].source_sample_rate;
        let left_frames = self
            .timebase
            .ticks_to_frames_between(overlap_start, overlap_end, left_rate)
            .min(self.audio_clips[left_index].timeline_duration.frames);
        let right_frames = self
            .timebase
            .ticks_to_frames_between(overlap_start, overlap_end, right_rate)
            .min(self.audio_clips[right_index].timeline_duration.frames);
        self.audio_clips[left_index].fade_out = FrameDuration {
            frames: left_frames,
            sample_rate: left_rate,
        };
        self.audio_clips[right_index].fade_in = FrameDuration {
            frames: right_frames,
            sample_rate: right_rate,
        };
        self.revision = self.revision.saturating_add(1);
        Ok(())
    }
}

impl Arrangement {
    /// Validates and normalizes the arrangement and its owned concepts.
    pub(crate) fn validate_and_normalize(arrangement: &mut Arrangement) -> Result<(), String> {
        if arrangement.audio_clips.len() > 512 {
            return Err("An arrangement cannot contain more than 512 audio clips.".into());
        }
        let timebase = &arrangement.timebase;
        if timebase.validate().is_err() {
            return Err("Arrangement timebase is invalid.".into());
        }
        if arrangement.tracks.len() > 128 {
            return Err("An arrangement cannot contain more than 128 tracks.".into());
        }
        let mut unique_track_ids = std::collections::HashSet::new();
        for track in &mut arrangement.tracks {
            if !unique_track_ids.insert(track.id.clone()) {
                return Err("Tracks require non-empty ids and names.".into());
            }
            track.validate_and_normalize()?;
        }
        arrangement.validate_mixer()?;
        let audio_clips = std::mem::take(&mut arrangement.audio_clips);
        let mut normalized_clips = Vec::with_capacity(audio_clips.len());
        let mut clip_ids = std::collections::HashSet::new();
        for mut clip in audio_clips {
            if !clip_ids.insert(clip.id.clone()) {
                return Err("Audio clips require ids, names, tracks and asset ids.".into());
            }
            clip.validate_and_normalize()?;
            arrangement
                .validate_audio_clip(&clip)
                .map_err(|error| error.to_string())?;
            normalized_clips.push(clip);
        }
        arrangement.audio_clips = normalized_clips;
        if arrangement.midi_clips.len() > 256 {
            return Err("An arrangement cannot contain more than 256 MIDI clips.".into());
        }
        let track_ids = arrangement
            .tracks
            .iter()
            .map(|track| &track.id)
            .collect::<std::collections::HashSet<_>>();
        for clip in &mut arrangement.midi_clips {
            if !clip_ids.insert(clip.id.clone()) {
                return Err("Timeline clip ids must be unique across audio and MIDI clips.".into());
            }
            let track = arrangement
                .tracks
                .iter()
                .find(|track| track.id == clip.track_id);
            clip.validate_and_normalize(track)?;
        }
        if arrangement.automation_lanes.len() > automation::MAX_AUTOMATION_LANES {
            return Err("an arrangement cannot contain more than 16384 automation lanes".into());
        }
        let mut lane_keys = std::collections::HashSet::new();
        let mut lane_ids = std::collections::HashSet::new();
        for lane in &arrangement.automation_lanes {
            if lane.id.as_str().trim().is_empty() || !lane_ids.insert(&lane.id) {
                return Err(format!(
                    "automation lane '{}' has an invalid or duplicate id",
                    lane.id
                ));
            }
            arrangement.validate_automation_lane_target(lane)?;
            if !lane_keys.insert(&lane.target) {
                return Err(format!("automation lane '{}' duplicates a target", lane.id));
            }
        }
        for lane in &mut arrangement.automation_lanes {
            lane.validate_and_normalize()?;
        }
        arrangement
            .automation_lanes
            .retain(|lane| !lane.points.is_empty());
        if arrangement.regions.len() > 256 {
            return Err("an arrangement cannot contain more than 256 timeline regions".into());
        }
        arrangement
            .regions
            .sort_by_key(|region| (region.start_tick, region.end_tick));
        let mut region_ids = std::collections::HashSet::new();
        for region in &mut arrangement.regions {
            if region.id.trim().is_empty()
                || !region_ids.insert(region.id.as_str())
                || region.name.trim().is_empty()
                || region.end_tick <= region.start_tick
            {
                return Err(
                    "timeline regions require unique ids, names, and positive ranges".into(),
                );
            }
            region.name = region.name.trim().chars().take(80).collect();
        }
        if arrangement.harmony_events.len() > 16_384 {
            return Err("an arrangement cannot contain more than 16,384 harmony events".into());
        }
        arrangement
            .harmony_events
            .sort_by_key(|event| (event.start_tick, event.end_tick, event.id.clone()));
        let mut harmony_event_ids = std::collections::HashSet::new();
        for event in &arrangement.harmony_events {
            if !harmony_event_ids.insert(event.id.as_str()) || event.validate().is_err() {
                return Err(
                    "harmony events require unique ids, positive ranges, and valid chords".into(),
                );
            }
        }
        if arrangement.recording_sessions.len() > 256
            || arrangement.recording_passes.len() > 4096
            || arrangement.takes.len() > 16_384
        {
            return Err(
                "An arrangement contains too many recording sessions, passes, or takes.".into(),
            );
        }
        let session_ids = arrangement
            .recording_sessions
            .iter()
            .map(|recording| &recording.id)
            .collect::<std::collections::HashSet<_>>();
        let passes_by_id = arrangement
            .recording_passes
            .iter()
            .map(|pass| (pass.id.as_str(), pass))
            .collect::<std::collections::HashMap<_, _>>();
        let takes_by_id = arrangement
            .takes
            .iter()
            .map(|take| (&take.id, take))
            .collect::<std::collections::HashMap<_, _>>();
        if session_ids.len() != arrangement.recording_sessions.len()
            || passes_by_id.len() != arrangement.recording_passes.len()
            || takes_by_id.len() != arrangement.takes.len()
        {
            return Err("Recording Session, Pass, and Take IDs must be unique.".into());
        }
        let audio_clips_by_id = arrangement
            .audio_clips
            .iter()
            .map(|clip| (&clip.id, clip))
            .collect::<std::collections::HashMap<_, _>>();
        let midi_clips_by_id = arrangement
            .midi_clips
            .iter()
            .map(|clip| (&clip.id, clip))
            .collect::<std::collections::HashMap<_, _>>();
        for recording in &arrangement.recording_sessions {
            let mut slot_track_ids = std::collections::HashSet::new();
            if recording.id.as_str().trim().is_empty()
                || recording.id.validate().is_err()
                || recording.track_slots.iter().any(|slot| {
                    let take = takes_by_id.get(&slot.active_take_id);
                    let audio_clip = audio_clips_by_id.get(&slot.timeline_clip_id);
                    let midi_clip = midi_clips_by_id.get(&slot.timeline_clip_id);
                    !slot_track_ids.insert(&slot.track_id)
                        || !track_ids.contains(&slot.track_id)
                        || take.is_none_or(|take| {
                            take.session_id != recording.id || take.track_id != slot.track_id
                        })
                        || match (audio_clip, midi_clip) {
                            (Some(clip), None) => {
                                clip.track_id != slot.track_id
                                    || clip.recording_take_id.as_ref() != Some(&slot.active_take_id)
                            }
                            (None, Some(clip)) => {
                                clip.track_id != slot.track_id
                                    || clip.recording_take_id.as_ref() != Some(&slot.active_take_id)
                            }
                            _ => true,
                        }
                })
                || recording.pass_ids.iter().any(|id| {
                    passes_by_id
                        .get(id.as_str())
                        .is_none_or(|pass| pass.session_id != recording.id)
                })
            {
                return Err(
                    "Recording Sessions contain invalid track, take, or range references.".into(),
                );
            }
        }
        for pass in &arrangement.recording_passes {
            let mut pass_take_ids = std::collections::HashSet::new();
            if pass.id.trim().is_empty()
                || !session_ids.contains(&pass.session_id)
                || pass.ordinal == 0
                || pass.duration_ticks == 0
                || pass.track_take_ids.iter().any(|id| {
                    !pass_take_ids.insert(id)
                        || takes_by_id.get(id).is_none_or(|take| {
                            take.pass_id != pass.id || take.session_id != pass.session_id
                        })
                })
            {
                return Err("Recording Passes contain invalid references or ranges.".into());
            }
        }
        for take in &arrangement.takes {
            let pass = passes_by_id.get(take.pass_id.as_str());
            let audio_sources_valid = take
                .raw_audio
                .iter()
                .chain(take.processed_audio.iter())
                .all(|source| {
                    !source.asset_id.as_str().trim().is_empty()
                        && source.source_end_sample > source.source_start_sample
                        && source.sample_rate > 0
                        && (source.tail_end_sample == 0
                            || source.tail_end_sample >= source.source_end_sample)
                });
            let has_audio_source = take.raw_audio.is_some() || take.processed_audio.is_some();
            if take.id.as_str().trim().is_empty()
                || take.id.validate().is_err()
                || !session_ids.contains(&take.session_id)
                || pass.is_none_or(|pass| {
                    pass.session_id != take.session_id || !pass.track_take_ids.contains(&take.id)
                })
                || !track_ids.contains(&take.track_id)
                || take.duration_ticks == 0
                || take.source_end_sample <= take.source_start_sample
                || (!has_audio_source && take.midi_asset_id.is_none())
                || !audio_sources_valid
            {
                return Err(
                    "Recording Takes contain invalid session, pass, track, or range references."
                        .into(),
                );
            }
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::DomainError;
    use crate::domain::asset::mint_asset_id;
    use crate::domain::recording::{
        RecordingPassRecord, RecordingSessionRecord, RecordingSessionTrackSlot,
        RecordingTakeRecord, TakeAudioSource,
    };
    use crate::domain::session::CreativeSession;
    use crate::domain::timeline::{ProjectTimebase, TIMELINE_PPQ, TimelineTick};
    use crate::test_support::{clip_id, recording_session_id, take_id, track_id};

    #[test]
    fn merge_audio_clips_preserves_outer_fades_and_rejects_changes_to_the_sound() {
        let mut arrangement = Arrangement::default();
        arrangement
            .tracks
            .push(Track::audio(track_id("audio"), "Audio".into()));
        let mut clip = AudioClip::full_source(
            clip_id("left"),
            "Clip".into(),
            track_id("audio"),
            crate::domain::asset::mint_asset_id(),
            TimelineTick(0),
            48_000,
            96_000,
        );
        clip.fade_in.frames = 240;
        clip.fade_out.frames = 480;
        arrangement.add_audio_clip(clip.clone(), |_| true).unwrap();
        arrangement
            .split_audio_clip(&clip_id("left"), TimelineTick(1920), clip_id("right"))
            .unwrap();
        let split = arrangement.clone();
        for change in 0..5 {
            let mut invalid = split.clone();
            let right = &mut invalid.audio_clips[1];
            match change {
                0 => right.gain_db = -6.0,
                1 => right.fade_in.frames = 10,
                2 => right.start_tick.0 += 1,
                3 => right.source_range.start += 1,
                _ => right.loop_enabled = true,
            }
            let before = invalid.clone();
            assert!(
                invalid
                    .merge_audio_clips(&clip_id("left"), &clip_id("right"))
                    .is_err()
            );
            assert_eq!(invalid, before);
        }

        arrangement
            .merge_audio_clips(&clip_id("left"), &clip_id("right"))
            .unwrap();

        assert_eq!(arrangement.audio_clips, vec![clip]);
        assert_eq!(arrangement.revision, split.revision + 1);
    }

    #[test]
    fn quantize_notes_uses_arrangement_boundaries_and_preserves_unselected_notes() {
        for (clip_start, grid, expected) in [
            (0, 960, vec![0, 960, 960]),
            (1920, 960, vec![0, 960, 960]),
            (2160, 960, vec![0, 720, 720]),
            (2160, 320, vec![80, 720, 1040]),
        ] {
            // Arrange
            let mut session = CreativeSession::new(0);
            session
                .arrangement
                .tracks
                .push(Track::instrument(track_id("track:1"), "Instrument".into()));
            let notes: Vec<_> = [100, 720, 1000, 123]
                .into_iter()
                .enumerate()
                .map(|(index, tick)| MidiNote {
                    lyric: None,
                    id: format!("note:{index}"),
                    note: 60,
                    start_tick: TimelineTick(tick),
                    duration_ticks: 120,
                    velocity: 96,
                    channel: 1,
                })
                .collect();
            let unselected = notes[3].clone();
            session.arrangement.midi_clips.push(MidiClip {
                instrument_control_events: Vec::new(),
                id: clip_id("clip:1"),
                name: "Clip".into(),
                track_id: track_id("track:1"),
                asset_id: None,
                start_tick: TimelineTick(clip_start),
                duration_ticks: 3840,
                notes,
                events: vec![],
                muted: false,
                loop_enabled: false,
                recording_take_id: None,
            });

            // Act
            session
                .arrangement
                .quantize_midi_notes(
                    &clip_id("clip:1"),
                    &["note:0".into(), "note:1".into(), "note:2".into()],
                    grid,
                )
                .unwrap();

            // Assert
            let notes = &session.arrangement.midi_clips[0].notes;
            assert_eq!(
                notes[..3]
                    .iter()
                    .map(|note| note.start_tick.0)
                    .collect::<Vec<_>>(),
                expected
            );
            assert_eq!(notes[3], unselected);
        }
    }

    #[test]
    fn split_trim_and_merge_preserve_performance_events() {
        // Arrange
        let mut arrangement = Arrangement::default();
        arrangement
            .tracks
            .push(Track::instrument(track_id("track"), "Instrument".into()));
        arrangement.midi_clips.push(MidiClip {
            id: clip_id("clip"),
            name: "Clip".into(),
            track_id: track_id("track"),
            asset_id: None,
            start_tick: TimelineTick(960),
            duration_ticks: 1920,
            notes: [120, 1020]
                .into_iter()
                .map(|tick| MidiNote {
                    id: format!("note:{tick}"),
                    lyric: None,
                    note: 60,
                    start_tick: TimelineTick(tick),
                    duration_ticks: 120,
                    velocity: 90,
                    channel: 1,
                })
                .collect(),
            events: [100, 1160]
                .into_iter()
                .map(|tick| MidiEvent {
                    id: format!("midi:{tick}"),
                    kind: super::midi_clip::MidiEventKind::ControlChange,
                    tick: TimelineTick(tick),
                    channel: 1,
                    data1: 1,
                    data2: 64,
                })
                .collect(),
            instrument_control_events: [0, 960, 1920]
                .into_iter()
                .enumerate()
                .map(|(order, tick)| super::midi_clip::InstrumentControlEvent {
                    id: format!("event:{order}"),
                    tick: TimelineTick(tick),
                    source_order: order as u32,
                    kind: super::midi_clip::InstrumentControlEventKind::PitchBend {
                        value: 0.12345,
                    },
                })
                .collect(),
            muted: false,
            loop_enabled: false,
            recording_take_id: None,
        });
        let mut trimmed = arrangement.clone();

        // Act
        arrangement
            .split_midi_clip(&clip_id("clip"), TimelineTick(1920), clip_id("right"))
            .unwrap();
        trimmed
            .trim_midi_clip(&clip_id("clip"), TimelineTick(1920), 960)
            .unwrap();

        // Assert
        assert_eq!(arrangement.midi_clips[0].instrument_control_events.len(), 1);
        let right = &arrangement.midi_clips[1].instrument_control_events;
        assert_eq!(
            right
                .iter()
                .map(|event| (event.tick.0, event.source_order))
                .collect::<Vec<_>>(),
            [(0, 1), (960, 2)]
        );
        assert_eq!(trimmed.midi_clips[0].instrument_control_events, *right);
        assert!(right.iter().all(|event| event.kind
            == super::midi_clip::InstrumentControlEventKind::PitchBend { value: 0.12345 }));

        // A rejected merge leaves both clips intact.
        arrangement.midi_clips[1].muted = true;
        let before = arrangement.clone();
        assert!(
            arrangement
                .merge_midi_clips(&clip_id("clip"), &clip_id("right"))
                .is_err()
        );
        assert_eq!(arrangement, before);
        arrangement.midi_clips[1].muted = false;

        arrangement
            .merge_midi_clips(&clip_id("clip"), &clip_id("right"))
            .unwrap();
        assert_eq!(
            arrangement.midi_clips[0]
                .notes
                .iter()
                .map(|note| note.start_tick.0)
                .collect::<Vec<_>>(),
            [120, 1020]
        );
        assert_eq!(
            arrangement.midi_clips[0]
                .events
                .iter()
                .map(|event| event.tick.0)
                .collect::<Vec<_>>(),
            [100, 1160]
        );
        assert_eq!(arrangement.midi_clips.len(), 1);
        assert_eq!(arrangement.midi_clips[0].duration_ticks, 1920);
        assert_eq!(
            arrangement.midi_clips[0]
                .instrument_control_events
                .iter()
                .map(|event| (event.tick.0, event.source_order))
                .collect::<Vec<_>>(),
            [(0, 0), (960, 1), (1920, 2)]
        );

        // Duplicating a clip retains clip-local identities; merging keeps them unique.
        arrangement
            .duplicate_midi_clip(&clip_id("clip"), clip_id("copy"))
            .unwrap();
        arrangement
            .merge_midi_clips(&clip_id("clip"), &clip_id("copy"))
            .unwrap();
        let clip = &arrangement.midi_clips[0];
        assert_eq!(
            clip.instrument_control_events
                .iter()
                .filter(|event| event.tick.0 == 1920)
                .map(|event| event.source_order)
                .collect::<Vec<_>>(),
            [2, 3]
        );
        assert_eq!(clip.notes.len(), 4);
        assert_eq!(clip.events.len(), 4);
        assert_eq!(clip.instrument_control_events.len(), 6);
        assert_eq!(
            clip.notes
                .iter()
                .map(|note| &note.id)
                .collect::<std::collections::HashSet<_>>()
                .len(),
            4
        );
        assert_eq!(
            clip.events
                .iter()
                .map(|event| &event.id)
                .collect::<std::collections::HashSet<_>>()
                .len(),
            4
        );
        assert_eq!(
            clip.instrument_control_events
                .iter()
                .map(|event| &event.id)
                .collect::<std::collections::HashSet<_>>()
                .len(),
            6
        );
    }

    fn session_with_recording_relations() -> CreativeSession {
        let mut session = CreativeSession::new(0);
        session
            .arrangement
            .tracks
            .push(Track::audio(track_id("track:audio"), "Audio".into()));
        let asset_id = mint_asset_id();
        let take = RecordingTakeRecord {
            id: take_id("take:1"),
            session_id: recording_session_id("recording:1"),
            pass_id: "pass:1".into(),
            track_id: track_id("track:audio"),
            start_tick: TimelineTick(0),
            duration_ticks: 960,
            source_start_sample: 0,
            source_end_sample: 48_000,
            raw_audio: Some(TakeAudioSource {
                asset_id: asset_id.clone(),
                source_start_sample: 0,
                source_end_sample: 48_000,
                tail_end_sample: 48_000,
                sample_rate: 48_000,
            }),
            processed_audio: None,
            midi_asset_id: None,
        };
        let mut clip = AudioClip::full_source(
            clip_id("clip:1"),
            "Take".into(),
            track_id("track:audio"),
            asset_id,
            TimelineTick(0),
            48_000,
            48_000,
        );
        clip.recording_take_id = Some(take.id.clone());
        session.arrangement.audio_clips.push(clip);
        session.arrangement.takes.push(take);
        session
            .arrangement
            .recording_passes
            .push(RecordingPassRecord {
                id: "pass:1".into(),
                session_id: recording_session_id("recording:1"),
                ordinal: 1,
                start_tick: TimelineTick(0),
                duration_ticks: 960,
                partial_start: false,
                partial_end: false,
                track_take_ids: vec![take_id("take:1")],
            });
        session
            .arrangement
            .recording_sessions
            .push(RecordingSessionRecord {
                id: recording_session_id("recording:1"),
                start_tick: TimelineTick(0),
                track_slots: vec![RecordingSessionTrackSlot {
                    track_id: track_id("track:audio"),
                    active_take_id: take_id("take:1"),
                    timeline_clip_id: clip_id("clip:1"),
                }],
                pass_ids: vec!["pass:1".into()],
            });
        session
    }

    #[test]
    fn update_timebase_changes_the_project_clock_once() {
        let mut arrangement = Arrangement::default();
        let revision = arrangement.revision;
        arrangement
            .update_timebase(crate::ProjectTimebase {
                ppq: TIMELINE_PPQ,
                tempo_changes: vec![crate::TempoChange { tick: 0, bpm: 98.5 }],
                time_signature_changes: vec![crate::TimeSignatureChange {
                    tick: 0,
                    numerator: 7,
                    denominator: 8,
                }],
            })
            .unwrap();

        assert_eq!(arrangement.timebase.tempo_changes[0].bpm, 98.5);
        assert_eq!(arrangement.timebase.time_signature_changes[0].numerator, 7);
        assert_eq!(arrangement.revision, revision + 1);
        assert!(
            arrangement
                .update_timebase(ProjectTimebase {
                    tempo_changes: vec![crate::TempoChange { tick: 0, bpm: 0.0 }],
                    ..arrangement.timebase.clone()
                })
                .is_err()
        );
    }

    #[test]
    fn timeline_regions_allow_overlap_and_nesting_but_require_valid_ranges() {
        let mut arrangement = Arrangement::default();
        arrangement
            .add_region(TimelineRegion {
                id: "region:outer".into(),
                name: "A".into(),
                start_tick: TimelineTick(0),
                end_tick: TimelineTick(3_840),
            })
            .unwrap();
        arrangement
            .add_region(TimelineRegion {
                id: "region:inner".into(),
                name: "A".into(),
                start_tick: TimelineTick(960),
                end_tick: TimelineTick(1_920),
            })
            .unwrap();
        assert_eq!(arrangement.regions.len(), 2);
        assert!(
            arrangement
                .add_region(TimelineRegion {
                    id: "region:empty".into(),
                    name: " ".into(),
                    start_tick: TimelineTick(0),
                    end_tick: TimelineTick(960),
                })
                .is_err()
        );
        assert!(
            arrangement
                .add_region(TimelineRegion {
                    id: "region:inverted".into(),
                    name: "B".into(),
                    start_tick: TimelineTick(1_920),
                    end_tick: TimelineTick(960),
                })
                .is_err()
        );
    }

    #[test]
    fn harmony_events_are_sorted_without_rejecting_overlap_or_gaps() {
        use crate::domain::music::{HarmonyChord, HarmonyEvent};

        let chord = HarmonyChord::resolve("C").unwrap();
        let mut arrangement = Arrangement {
            harmony_events: vec![
                HarmonyEvent {
                    id: "harmony:late".into(),
                    start_tick: TimelineTick(1_920),
                    end_tick: TimelineTick(3_840),
                    chord: chord.clone(),
                },
                HarmonyEvent {
                    id: "harmony:overlap".into(),
                    start_tick: TimelineTick(960),
                    end_tick: TimelineTick(2_880),
                    chord: chord.clone(),
                },
                HarmonyEvent {
                    id: "harmony:gap".into(),
                    start_tick: TimelineTick(4_800),
                    end_tick: TimelineTick(5_760),
                    chord,
                },
            ],
            ..Arrangement::default()
        };

        Arrangement::validate_and_normalize(&mut arrangement).unwrap();

        assert_eq!(
            arrangement
                .harmony_events
                .iter()
                .map(|event| event.id.as_str())
                .collect::<Vec<_>>(),
            ["harmony:overlap", "harmony:late", "harmony:gap"]
        );
    }

    #[test]
    fn harmony_event_ids_must_be_unique_during_normalization() {
        use crate::domain::music::{HarmonyChord, HarmonyEvent};

        let event = HarmonyEvent {
            id: "harmony:duplicate".into(),
            start_tick: TimelineTick(0),
            end_tick: TimelineTick(960),
            chord: HarmonyChord::resolve("C").unwrap(),
        };
        let mut arrangement = Arrangement {
            harmony_events: vec![event.clone(), event],
            ..Arrangement::default()
        };

        assert!(Arrangement::validate_and_normalize(&mut arrangement).is_err());
    }

    #[test]
    fn recording_relation_validation_rejects_duplicates_and_cross_links() {
        let valid = session_with_recording_relations()
            .validate_and_normalize()
            .unwrap();

        let mut duplicate = valid.clone();
        duplicate
            .arrangement
            .takes
            .push(duplicate.arrangement.takes[0].clone());
        assert!(duplicate.validate_and_normalize().is_err());

        let mut wrong_pass = valid.clone();
        wrong_pass.arrangement.recording_passes[0].track_take_ids = vec![take_id("missing-take")];
        assert!(wrong_pass.validate_and_normalize().is_err());

        let mut wrong_slot = valid;
        wrong_slot.arrangement.recording_sessions[0].track_slots[0].active_take_id =
            take_id("missing-take");
        assert!(wrong_slot.validate_and_normalize().is_err());

        let mut missing_from_pass = session_with_recording_relations();
        missing_from_pass.arrangement.recording_passes[0]
            .track_take_ids
            .clear();
        assert!(missing_from_pass.validate_and_normalize().is_err());
    }

    #[test]
    fn deleting_a_recording_slot_clip_prunes_only_its_canonical_take_links() {
        let mut session = session_with_recording_relations();
        let mut copy = session.arrangement.audio_clips[0].clone();
        copy.id = clip_id("clip:copy");
        session.arrangement.audio_clips.push(copy);

        session
            .arrangement
            .remove_timeline_clips(&[clip_id("clip:copy")], &[])
            .unwrap();
        assert_eq!(session.arrangement.takes.len(), 1);
        assert_eq!(session.arrangement.recording_sessions.len(), 1);

        session
            .arrangement
            .remove_timeline_clips(&[clip_id("clip:1")], &[])
            .unwrap();
        assert!(session.arrangement.takes.is_empty());
        assert!(session.arrangement.recording_passes.is_empty());
        assert!(session.arrangement.recording_sessions.is_empty());
        assert!(session.validate_and_normalize().is_ok());
    }

    #[test]
    fn deleting_a_slot_detaches_a_remaining_copy_clip_from_the_removed_take() {
        let mut session = session_with_recording_relations();
        let mut copy = session.arrangement.audio_clips[0].clone();
        copy.id = clip_id("clip:copy");
        let asset_id = copy.asset_id.clone();
        session.arrangement.audio_clips.push(copy);

        session
            .arrangement
            .remove_timeline_clips(&[clip_id("clip:1")], &[])
            .unwrap();

        let copy = session
            .arrangement
            .audio_clips
            .iter()
            .find(|clip| clip.id == clip_id("clip:copy"))
            .unwrap();
        assert!(copy.recording_take_id.is_none());
        assert_eq!(copy.asset_id, asset_id);
        assert!(session.validate_and_normalize().is_ok());
    }

    #[test]
    fn deleting_a_recorded_track_prunes_relations_but_not_assets() {
        let mut session = session_with_recording_relations();
        let asset_id = session.arrangement.takes[0]
            .raw_audio
            .as_ref()
            .unwrap()
            .asset_id
            .clone();
        session
            .arrangement
            .remove_track(&track_id("track:audio"))
            .unwrap();
        assert!(session.arrangement.takes.is_empty());
        assert!(session.arrangement.recording_passes.is_empty());
        assert!(session.arrangement.recording_sessions.is_empty());
        // The domain intentionally holds no asset store and therefore cannot
        // delete this source reference from storage.
        assert!(!asset_id.as_str().is_empty());
        assert!(session.validate_and_normalize().is_ok());
    }

    #[test]
    fn moving_a_recording_slot_clip_to_another_track_is_rejected() {
        let mut session = session_with_recording_relations();
        session
            .arrangement
            .tracks
            .push(Track::audio(track_id("track:other"), "Other".into()));
        let error = session
            .arrangement
            .move_audio_clips(vec![AudioClipMove {
                clip_id: clip_id("clip:1"),
                track_id: track_id("track:other"),
                start_tick: TimelineTick(0),
            }])
            .unwrap_err();
        assert!(matches!(error, DomainError::InvalidClip(_)));
    }
    #[test]
    fn ppq_changes_rescale_musical_events_atomically() {
        let mut arrangement = Arrangement::default();
        arrangement
            .tracks
            .push(Track::instrument(track_id("lead"), "Lead".into()));
        arrangement.midi_clips.push(MidiClip {
            id: clip_id("clip"),
            name: "Notes".into(),
            track_id: track_id("lead"),
            asset_id: None,
            start_tick: TimelineTick(960),
            duration_ticks: 3840,
            notes: vec![MidiNote {
                lyric: None,
                id: "note".into(),
                note: 60,
                velocity: 100,
                channel: 1,
                start_tick: TimelineTick(480),
                duration_ticks: 960,
            }],
            events: Vec::new(),
            instrument_control_events: vec![InstrumentControlEvent {
                id: "ramp".into(),
                tick: TimelineTick(240),
                source_order: 0,
                kind: InstrumentControlEventKind::ParameterRamp {
                    parameter: "gain".into(),
                    from_value: 0.0,
                    to_value: 1.0,
                    duration_ticks: 960,
                },
            }],
            muted: false,
            loop_enabled: false,
            recording_take_id: None,
        });
        arrangement.timebase.tempo_changes.push(crate::TempoChange {
            tick: 960,
            bpm: 90.0,
        });
        arrangement
            .timebase
            .time_signature_changes
            .push(crate::TimeSignatureChange {
                tick: 960,
                numerator: 3,
                denominator: 4,
            });
        let original = arrangement.clone();
        let mut timebase = arrangement.timebase.clone();
        timebase.ppq = 3360;

        let mut tempo_edit = timebase.clone();
        tempo_edit.tempo_changes[1].bpm = 100.0;
        let mut meter_edit = timebase.clone();
        meter_edit.time_signature_changes[1].numerator = 5;
        for simultaneous in [tempo_edit, meter_edit] {
            assert!(arrangement.update_timebase(simultaneous).is_err());
            assert_eq!(arrangement, original);
        }

        arrangement.update_timebase(timebase).unwrap();

        let clip = &arrangement.midi_clips[0];
        assert_eq!(clip.start_tick, TimelineTick(3360));
        assert_eq!(clip.notes[0].start_tick, TimelineTick(1680));
        assert_eq!(clip.notes[0].duration_ticks, 3360);
        assert_eq!(clip.instrument_control_events[0].tick, TimelineTick(840));
        assert!(matches!(
            clip.instrument_control_events[0].kind,
            InstrumentControlEventKind::ParameterRamp {
                duration_ticks: 3360,
                ..
            }
        ));
        assert_eq!(arrangement.timebase.tempo_changes[1].tick, 3360);
        assert_eq!(arrangement.timebase.time_signature_changes[1].tick, 3360);
        assert_eq!(arrangement.timebase.tempo_changes[1].bpm, 90.0);
        assert_eq!(arrangement.timebase.time_signature_changes[1].numerator, 3);
        assert!(
            (original.timebase.ticks_to_seconds(1440)
                - arrangement.timebase.ticks_to_seconds(5040))
            .abs()
                < 1e-12
        );

        let previous = arrangement.clone();
        let mut inexact = arrangement.timebase.clone();
        inexact.ppq = 1;
        assert!(arrangement.update_timebase(inexact).is_err());
        assert_eq!(arrangement, previous);
        let mut edited = arrangement.timebase.clone();
        edited.tempo_changes[1].tick = 6720;
        edited.time_signature_changes[1].tick = 6720;
        arrangement.update_timebase(edited.clone()).unwrap();
        assert_eq!(arrangement.timebase, edited);
        assert_eq!(arrangement.midi_clips, previous.midi_clips);
    }

    #[test]
    fn asset_visitor_covers_clips_and_every_take_source() {
        // Arrange
        let old = mint_asset_id();
        let new = mint_asset_id();
        let mut arrangement = Arrangement::default();
        arrangement.audio_clips.push(AudioClip::full_source(
            clip_id("clip:audio"),
            "Audio".into(),
            track_id("audio"),
            old.clone(),
            TimelineTick(0),
            48_000,
            480,
        ));
        arrangement.midi_clips.push(MidiClip {
            instrument_control_events: Vec::new(),
            id: clip_id("clip:midi"),
            name: "MIDI".into(),
            track_id: track_id("instrument"),
            asset_id: Some(old.clone()),
            start_tick: TimelineTick(0),
            duration_ticks: 960,
            notes: Vec::new(),
            events: Vec::new(),
            muted: false,
            loop_enabled: false,
            recording_take_id: None,
        });
        let source = TakeAudioSource {
            asset_id: old.clone(),
            source_start_sample: 0,
            source_end_sample: 1,
            tail_end_sample: 1,
            sample_rate: 48_000,
        };
        arrangement.takes.push(RecordingTakeRecord {
            id: take_id("take:1"),
            session_id: recording_session_id("recording:1"),
            pass_id: "pass:1".into(),
            track_id: track_id("audio"),
            start_tick: TimelineTick(0),
            duration_ticks: 1,
            source_start_sample: 0,
            source_end_sample: 1,
            raw_audio: Some(source.clone()),
            processed_audio: Some(source),
            midi_asset_id: Some(old.clone()),
        });

        // Act
        let mut visited = 0;
        arrangement.visit_asset_ids_mut(|asset_id| {
            if *asset_id == old {
                *asset_id = new.clone();
                visited += 1;
            }
        });

        // Assert
        assert_eq!(visited, 5);
        assert_eq!(arrangement.audio_clips[0].asset_id, new);
        assert_eq!(arrangement.midi_clips[0].asset_id, Some(new.clone()));
        let take = &arrangement.takes[0];
        assert_eq!(take.raw_audio.as_ref().unwrap().asset_id, new);
        assert_eq!(take.processed_audio.as_ref().unwrap().asset_id, new);
        assert_eq!(take.midi_asset_id, Some(new));
    }

    #[test]
    fn validation_rejects_a_clip_id_shared_by_audio_and_midi_clips() {
        // Arrange
        let mut arrangement = Arrangement::default();
        arrangement
            .tracks
            .push(Track::audio(track_id("audio"), "Audio".into()));
        arrangement.tracks.push(Track::instrument(
            track_id("instrument"),
            "Instrument".into(),
        ));
        arrangement.audio_clips.push(AudioClip::full_source(
            clip_id("clip:shared"),
            "Audio".into(),
            track_id("audio"),
            mint_asset_id(),
            TimelineTick(0),
            48_000,
            480,
        ));
        arrangement.midi_clips.push(MidiClip {
            instrument_control_events: Vec::new(),
            id: clip_id("clip:shared"),
            name: "MIDI".into(),
            track_id: track_id("instrument"),
            asset_id: None,
            start_tick: TimelineTick(0),
            duration_ticks: 960,
            notes: Vec::new(),
            events: Vec::new(),
            muted: false,
            loop_enabled: false,
            recording_take_id: None,
        });

        // Act and assert
        assert!(Arrangement::validate_and_normalize(&mut arrangement).is_err());
    }

    #[test]
    fn splitting_after_a_tempo_change_measures_frames_from_the_clip_start() {
        // Arrange
        let mut arrangement = Arrangement {
            timebase: ProjectTimebase {
                tempo_changes: vec![
                    crate::TempoChange {
                        tick: 0,
                        bpm: 120.0,
                    },
                    crate::TempoChange {
                        tick: 1920,
                        bpm: 60.0,
                    },
                ],
                ..ProjectTimebase::default()
            },
            ..Arrangement::default()
        };
        arrangement
            .tracks
            .push(Track::audio(track_id("audio"), "Audio".into()));
        arrangement.audio_clips.push(AudioClip::full_source(
            clip_id("clip:left"),
            "Clip".into(),
            track_id("audio"),
            mint_asset_id(),
            TimelineTick(1920),
            48_000,
            48_000,
        ));

        // Act
        arrangement
            .split_audio_clip(
                &clip_id("clip:left"),
                TimelineTick(2400),
                clip_id("clip:right"),
            )
            .unwrap();

        // Assert
        assert_eq!(arrangement.audio_clips[0].timeline_duration.frames, 24_000);
        assert_eq!(arrangement.audio_clips[1].timeline_duration.frames, 24_000);
    }

    #[test]
    fn crossfade_clamps_each_fade_to_the_clip_duration() {
        // Arrange
        let mut arrangement = Arrangement::default();
        arrangement
            .tracks
            .push(Track::audio(track_id("audio"), "Audio".into()));
        let first = AudioClip::full_source(
            clip_id("clip:a"),
            "A".into(),
            track_id("audio"),
            mint_asset_id(),
            TimelineTick(0),
            48_000,
            20,
        );
        let mut second = first.clone();
        second.id = clip_id("clip:b");
        arrangement.audio_clips.extend([first, second]);

        // Act
        arrangement
            .crossfade_audio_clips(&clip_id("clip:a"), &clip_id("clip:b"))
            .unwrap();

        // Assert
        assert_eq!(arrangement.audio_clips[0].fade_out.frames, 20);
        assert_eq!(arrangement.audio_clips[1].fade_in.frames, 20);
    }
}
