//! Recording completion and take application operations.

use super::*;

impl<'a, S> Application<'a, S>
where
    S: ProjectStorage + ?Sized,
{
    /// Merges the production fields owned by a completed recording onto the
    /// latest canonical snapshot.
    pub fn commit_recording(
        &mut self,
        base: &CreativeSession,
        candidate: CreativeSession,
    ) -> Result<Arc<CreativeSession>, ApplicationError> {
        self.core.commit_merged(
            self.storage,
            &self.source,
            base,
            candidate,
            merge_recording_session,
        )
    }

    /// Selects the raw or processed source for an Audio Clip backed by a Take.
    pub fn set_audio_clip_take_variant(
        &mut self,
        clip_id: &ClipId,
        variant: AudioTakeVariant,
    ) -> Result<Arc<CreativeSession>, ApplicationError> {
        self.commit(|session, _work| {
            apply_audio_clip_take_variant(session, clip_id, variant)
                .map_err(ApplicationError::InvalidCommand)
        })
    }

    /// Activates a recorded Take in its recording Session slot.
    ///
    /// MIDI take decoding remains host-specific; a decoded clip is supplied
    /// when the Take is MIDI-backed. Audio source selection and all canonical
    /// slot/clip updates stay in Core.
    pub fn activate_take(
        &mut self,
        session_id: &RecordingSessionId,
        take_id: &TakeId,
        midi_clip: Option<MidiClip>,
    ) -> Result<Arc<CreativeSession>, ApplicationError> {
        self.commit_arrangement(|arrangement| {
            let target_take = arrangement
                .takes
                .iter()
                .find(|take| take.session_id == *session_id && take.id == *take_id)
                .cloned()
                .ok_or_else(|| {
                    ApplicationError::InvalidCommand(format!(
                        "recording take is not registered: {take_id}"
                    ))
                })?;
            let timeline_clip_id = {
                let slot = arrangement
                    .recording_sessions
                    .iter_mut()
                    .find(|recording| recording.id == *session_id)
                    .and_then(|recording| {
                        recording
                            .track_slots
                            .iter_mut()
                            .find(|slot| slot.track_id == target_take.track_id)
                    })
                    .ok_or_else(|| {
                        ApplicationError::InvalidCommand(format!(
                            "recording session has no track slot for {}",
                            target_take.track_id
                        ))
                    })?;
                slot.active_take_id = take_id.clone();
                slot.timeline_clip_id.clone()
            };
            if let Some(clip) = arrangement
                .audio_clips
                .iter_mut()
                .find(|clip| clip.id == timeline_clip_id)
            {
                let source = target_take
                    .preferred_audio_source(clip.take_variant)
                    .cloned()
                    .ok_or_else(|| {
                        ApplicationError::InvalidCommand(
                            "the selected take has no audio asset".into(),
                        )
                    })?;
                apply_audio_source_to_clip(clip, &source);
                clip.recording_take_id = Some(take_id.clone());
            } else if target_take.midi_asset_id.is_some() {
                let source = midi_clip.ok_or_else(|| {
                    ApplicationError::InvalidCommand(
                        "the selected MIDI take has no decoded clip".into(),
                    )
                })?;
                let clip = arrangement
                    .midi_clips
                    .iter_mut()
                    .find(|clip| clip.id == timeline_clip_id)
                    .ok_or_else(|| {
                        ApplicationError::InvalidCommand(
                            "recording take slot has no MIDI clip".into(),
                        )
                    })?;
                clip.asset_id = target_take.midi_asset_id.clone();
                clip.notes = source.notes;
                clip.events = source.events;
                clip.duration_ticks = target_take.duration_ticks;
                clip.recording_take_id = Some(take_id.clone());
            } else {
                return Err(ApplicationError::InvalidCommand(
                    "recording take has no timeline source".into(),
                ));
            }
            arrangement.revision = arrangement.revision.saturating_add(1);
            Ok(())
        })
    }

    /// Places a recorded Take as a new timeline clip and returns the allocated
    /// clip identity.
    ///
    /// The host may provide a decoded MIDI clip because reading the source
    /// asset is an infrastructure concern. Core assigns the new clip identity
    /// and owns the arrangement mutation.
    pub fn place_take_as_separate_clip_with_created_ids(
        &mut self,
        take_id: &TakeId,
        mut midi_clip: Option<MidiClip>,
    ) -> Result<super::ApplicationMutation, ApplicationError> {
        self.commit_arrangement_with_created_ids(|arrangement, created| {
            let take = arrangement
                .takes
                .iter()
                .find(|take| take.id == *take_id)
                .cloned()
                .ok_or_else(|| {
                    ApplicationError::InvalidCommand(format!(
                        "recording take is not registered: {take_id}"
                    ))
                })?;
            if let Some(source) = arrangement
                .audio_clips
                .iter()
                .find(|clip| clip.recording_take_id.as_ref() == Some(take_id))
                .cloned()
            {
                let mut clip = source;
                clip.id = next_typed_id("clip:take-place");
                super::record_created(created, CreatedEntityKind::AudioClips, clip.id.to_string());
                clip.muted = true;
                arrangement.audio_clips.push(clip);
            } else if take.raw_audio.is_some() || take.processed_audio.is_some() {
                let slot_clip_id = arrangement
                    .recording_sessions
                    .iter()
                    .find(|recording| recording.id == take.session_id)
                    .and_then(|recording| {
                        recording
                            .track_slots
                            .iter()
                            .find(|slot| slot.track_id == take.track_id)
                    })
                    .map(|slot| slot.timeline_clip_id.clone())
                    .ok_or_else(|| {
                        ApplicationError::InvalidCommand(
                            "recording take track slot is unavailable".into(),
                        )
                    })?;
                let mut clip = arrangement
                    .audio_clips
                    .iter()
                    .find(|clip| clip.id == slot_clip_id)
                    .cloned()
                    .ok_or_else(|| {
                        ApplicationError::InvalidCommand(
                            "recording take slot has no audio clip".into(),
                        )
                    })?;
                clip.id = next_typed_id("clip:take-place");
                super::record_created(created, CreatedEntityKind::AudioClips, clip.id.to_string());
                clip.start_tick = take.start_tick;
                let source = take
                    .preferred_audio_source(clip.take_variant)
                    .cloned()
                    .ok_or_else(|| {
                        ApplicationError::InvalidCommand(
                            "recording take has no usable audio asset".into(),
                        )
                    })?;
                apply_audio_source_to_clip(&mut clip, &source);
                clip.recording_take_id = Some(take.id);
                clip.muted = true;
                arrangement.audio_clips.push(clip);
            } else if take.midi_asset_id.is_some() {
                let mut clip = midi_clip.take().ok_or_else(|| {
                    ApplicationError::InvalidCommand(
                        "the selected MIDI take has no decoded clip".into(),
                    )
                })?;
                clip.id = next_typed_id("midi-clip:take-place");
                super::record_created(created, CreatedEntityKind::MidiClips, clip.id.to_string());
                clip.recording_take_id = Some(take.id);
                clip.muted = true;
                arrangement.midi_clips.push(clip);
            } else {
                return Err(ApplicationError::InvalidCommand(format!(
                    "recording take has no timeline clip: {take_id}"
                )));
            }
            arrangement.revision = arrangement.revision.saturating_add(1);
            Ok(())
        })
    }

    /// Repoints every production reference from one Asset id to another.
    pub fn replace_asset_references(
        &mut self,
        old_asset_id: &AssetId,
        new_asset_id: AssetId,
    ) -> Result<Arc<CreativeSession>, ApplicationError> {
        self.commit(|session, _work| {
            let mut replaced = false;
            session.arrangement.visit_asset_ids_mut(|asset_id| {
                if *asset_id == *old_asset_id {
                    *asset_id = new_asset_id.clone();
                    replaced = true;
                }
            });
            if !replaced {
                return Err(ApplicationError::InvalidCommand(format!(
                    "asset is not referenced by the project: {old_asset_id}"
                )));
            }
            session.arrangement.revision = session.arrangement.revision.saturating_add(1);
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::asset::mint_asset_id;
    use crate::test_support::{MemoryStorage, app_core, clip_id, commit_source, track_id};

    #[test]
    fn replace_asset_references_updates_midi_clips_and_rejects_no_matches() {
        // Arrange
        let old = mint_asset_id();
        let new = mint_asset_id();
        let mut session = CreativeSession::new(1);
        session
            .arrangement
            .tracks
            .push(Track::audio(track_id("track:audio"), "Audio".into()));
        session.arrangement.tracks.push(Track::instrument(
            track_id("track:instrument"),
            "Keys".into(),
        ));
        session.arrangement.audio_clips.push(AudioClip::full_source(
            clip_id("clip:audio"),
            "Audio".into(),
            track_id("track:audio"),
            old.clone(),
            TimelineTick(0),
            48_000,
            480,
        ));
        session.arrangement.midi_clips.push(MidiClip {
            instrument_control_events: Vec::new(),
            id: clip_id("clip:midi"),
            name: "MIDI".into(),
            track_id: track_id("track:instrument"),
            asset_id: Some(old.clone()),
            start_tick: TimelineTick(0),
            duration_ticks: 960,
            notes: Vec::new(),
            events: Vec::new(),
            muted: false,
            loop_enabled: false,
            recording_take_id: None,
        });
        let storage = MemoryStorage::default();
        let mut core = app_core(session);

        // Act
        let committed = core
            .application(&storage, commit_source())
            .replace_asset_references(&old, new.clone())
            .unwrap();
        let error = core
            .application(&storage, commit_source())
            .replace_asset_references(&old, new.clone())
            .unwrap_err();

        // Assert
        assert_eq!(committed.arrangement.audio_clips[0].asset_id, new);
        assert_eq!(
            committed.arrangement.midi_clips[0].asset_id,
            Some(new.clone())
        );
        assert!(matches!(error, ApplicationError::InvalidCommand(_)));
    }
}
