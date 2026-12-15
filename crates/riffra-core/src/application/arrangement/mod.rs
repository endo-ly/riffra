//! Track, Clip, MIDI, and timeline application operations.

use super::*;

impl<'a, S> Application<'a, S>
where
    S: ProjectStorage + ?Sized,
{
    /// Lists Tracks from the canonical production state.
    pub fn list_tracks(&mut self) -> Result<Vec<Track>, ApplicationError> {
        Ok(self.core.snapshot().session.arrangement.tracks.clone())
    }

    /// Lists all Timeline Clips from the canonical production state.
    pub fn list_audio_clips(&mut self) -> Result<Vec<AudioClip>, ApplicationError> {
        Ok(self.core.snapshot().session.arrangement.audio_clips.clone())
    }

    /// Lists all MIDI Clips from the canonical production state.
    pub fn list_midi_clips(&mut self) -> Result<Vec<MidiClip>, ApplicationError> {
        Ok(self.core.snapshot().session.arrangement.midi_clips.clone())
    }

    /// Adds a Track and returns the identity allocated by Core.
    pub fn add_track_with_created_ids(
        &mut self,
        name: impl Into<String>,
        kind: TrackKind,
    ) -> Result<ApplicationMutation, ApplicationError> {
        let name = normalize_track_name(name.into())?;
        let id: TrackId = next_typed_id("track");
        let session = self.commit_arrangement(|arrangement| {
            let track = match kind {
                TrackKind::Audio => Track::audio(id.clone(), name),
                TrackKind::Instrument => Track::instrument(id.clone(), name),
            };
            arrangement.tracks.push(track);
            arrangement.revision = arrangement.revision.saturating_add(1);
            Ok(())
        })?;
        Ok(ApplicationMutation::one(
            session,
            CreatedEntityKind::Tracks,
            id.to_string(),
        ))
    }

    /// Removes a Track and its owned Timeline objects.
    pub fn remove_track(
        &mut self,
        track_id: &TrackId,
    ) -> Result<Arc<CreativeSession>, ApplicationError> {
        self.commit_arrangement(|arrangement| {
            arrangement.remove_track(track_id).map_err(Into::into)
        })
    }

    /// Duplicates a Track and returns every identity allocated for its copy.
    pub fn duplicate_track_with_created_ids(
        &mut self,
        track_id: &TrackId,
    ) -> Result<ApplicationMutation, ApplicationError> {
        let mutation = self.commit_with_created_ids(|session, work, created| {
            let arrangement = &mut session.arrangement;
            let source_index = arrangement
                .tracks
                .iter()
                .position(|track| track.id == *track_id)
                .ok_or_else(|| crate::DomainError::UnknownTrack(track_id.to_string()))?;
            let source = &arrangement.tracks[source_index];
            let source_lanes = arrangement
                .automation_lanes
                .iter()
                .filter(|lane| {
                    lane.target.is_on_track(
                        source,
                        &arrangement.mixer.sends,
                        &arrangement.mixer.sidechain_sends,
                    )
                })
                .cloned()
                .collect::<Vec<_>>();
            let mut device_ids = std::collections::HashMap::new();
            let mut send_ids = std::collections::HashMap::new();
            let operation_id = next_id("duplicate");
            let mut duplicate = source.clone();
            duplicate.id = next_typed_id("track:duplicate");
            duplicate.name = format!("{} copy", duplicate.name);
            if let Some(instrument) = &mut duplicate.instrument {
                let old_id = instrument.id.clone();
                instrument.id = next_typed_id("device:instrument");
                device_ids.insert(old_id, instrument.id.clone());
                record_created(
                    created,
                    CreatedEntityKind::Devices,
                    instrument.id.to_string(),
                );
            }
            for effect in &mut duplicate.effects {
                let old_id = effect.id.clone();
                effect.id = next_typed_id("device:effect");
                device_ids.insert(old_id, effect.id.clone());
                record_created(created, CreatedEntityKind::Devices, effect.id.to_string());
            }
            let duplicate_id = duplicate.id.clone();
            let sends = arrangement
                .mixer
                .sends
                .iter()
                .filter(|send| send.track_id == *track_id)
                .cloned()
                .map(|mut send| {
                    let old_id = send.id.clone();
                    send.id = next_typed_id("send");
                    send_ids.insert(old_id, send.id.clone());
                    send.track_id = duplicate_id.clone();
                    record_created(created, CreatedEntityKind::Sends, send.id.to_string());
                    send
                })
                .collect::<Vec<_>>();
            arrangement.mixer.sends.extend(sends);
            let mut sidechain_send_ids = std::collections::HashMap::new();
            let mut sidechain_sends = arrangement
                .mixer
                .sidechain_sends
                .iter()
                .filter(|send| send.source_track_id == *track_id)
                .cloned()
                .map(|mut send| {
                    let old_id = send.id.clone();
                    send.id = next_typed_id("sidechain-send");
                    sidechain_send_ids.insert(old_id, send.id.clone());
                    send.source_track_id = duplicate_id.clone();
                    record_created(
                        created,
                        CreatedEntityKind::SidechainSends,
                        send.id.to_string(),
                    );
                    send
                })
                .collect::<Vec<_>>();
            sidechain_sends.extend(
                arrangement
                    .mixer
                    .sidechain_sends
                    .iter()
                    .filter(|send| device_ids.contains_key(&send.target_device_id))
                    .cloned()
                    .map(|mut send| {
                        send.id = next_typed_id("sidechain-send");
                        send.target_device_id = device_ids[&send.target_device_id].clone();
                        record_created(
                            created,
                            CreatedEntityKind::SidechainSends,
                            send.id.to_string(),
                        );
                        send
                    }),
            );
            arrangement.mixer.sidechain_sends.extend(sidechain_sends);
            record_created(created, CreatedEntityKind::Tracks, duplicate_id.to_string());
            arrangement
                .tracks
                .insert(source_index.saturating_add(1), duplicate);
            let source_work = work.track(track_id);
            *work.track_mut(&duplicate_id) = source_work;

            let audio_clips = arrangement
                .audio_clips
                .iter()
                .filter(|clip| clip.track_id == *track_id)
                .map(AudioClip::clone_detached)
                .enumerate()
                .map(|(index, mut clip)| {
                    clip.id = ClipId::new(format!("clip:{operation_id}:{index}"))
                        .expect("generated clip id is valid");
                    clip.track_id = duplicate_id.clone();
                    record_created(created, CreatedEntityKind::AudioClips, clip.id.to_string());
                    clip
                })
                .collect::<Vec<_>>();
            arrangement.audio_clips.extend(audio_clips);

            let midi_clips = arrangement
                .midi_clips
                .iter()
                .filter(|clip| clip.track_id == *track_id)
                .map(MidiClip::clone_detached)
                .enumerate()
                .map(|(index, mut clip)| {
                    clip.id = ClipId::new(format!("midi-clip:{operation_id}:{index}"))
                        .expect("generated clip id is valid");
                    clip.track_id = duplicate_id.clone();
                    record_created(created, CreatedEntityKind::MidiClips, clip.id.to_string());
                    clip
                })
                .collect::<Vec<_>>();
            arrangement.midi_clips.extend(midi_clips);

            let automation_lanes = source_lanes
                .into_iter()
                .enumerate()
                .map(|(index, mut lane)| {
                    lane.id = AutomationLaneId::new(format!("automation:{duplicate_id}:{index}"))
                        .expect("generated automation lane id is valid");
                    match &mut lane.target {
                        AutomationTarget::TrackMix { track_id, .. } => {
                            *track_id = duplicate_id.clone()
                        }
                        AutomationTarget::DeviceParameter { device_id, .. } => {
                            *device_id = device_ids[device_id].clone()
                        }
                        AutomationTarget::SendLevel { send_id } => {
                            *send_id = send_ids[send_id].clone()
                        }
                        AutomationTarget::SidechainSendLevel { sidechain_send_id } => {
                            *sidechain_send_id = sidechain_send_ids[sidechain_send_id].clone()
                        }
                        _ => unreachable!("only track-owned targets are duplicated"),
                    }
                    record_created(
                        created,
                        CreatedEntityKind::AutomationLanes,
                        lane.id.to_string(),
                    );
                    for (point_index, point) in lane.points.iter_mut().enumerate() {
                        point.id = format!("automation-point:{operation_id}:{index}:{point_index}");
                    }
                    lane
                })
                .collect::<Vec<_>>();
            arrangement.automation_lanes.extend(automation_lanes);
            arrangement.revision = arrangement.revision.saturating_add(1);
            Ok(())
        })?;
        Ok(mutation)
    }

    /// Applies a validated Track mix and routing patch.
    pub fn update_track(
        &mut self,
        track_id: &TrackId,
        patch: TrackPatch,
    ) -> Result<Arc<CreativeSession>, ApplicationError> {
        self.commit(|session, work| {
            let track = session
                .arrangement
                .tracks
                .iter_mut()
                .find(|track| track.id == *track_id)
                .ok_or_else(|| crate::DomainError::UnknownTrack(track_id.to_string()))?;
            if let Some(name) = patch.name {
                let name = name.trim().chars().take(80).collect::<String>();
                if name.is_empty() {
                    return Err(crate::DomainError::InvalidClip(
                        "track name must not be empty".into(),
                    )
                    .into());
                }
                track.name = name;
            }
            if let Some(gain_db) = patch.gain_db {
                track.gain_db = gain_db;
            }
            if let Some(pan) = patch.pan {
                track.pan = pan;
            }
            if let Some(pan_law) = patch.pan_law {
                track.pan_law = pan_law;
            }
            if let Some(source) = patch.external_audio_source_track_ids {
                track.external_audio_source_track_ids = source;
            }
            let track_work = work.track_mut(track_id);
            if let Some(muted) = patch.muted {
                track_work.muted = muted;
            }
            if let Some(solo) = patch.solo {
                track_work.solo = solo;
            }
            if let Some(armed) = patch.armed {
                track_work.armed = armed;
            }
            if let Some(monitoring) = patch.monitoring {
                track_work.monitoring = monitoring;
            }
            if let Some(color) = patch.color {
                let trimmed = color.trim();
                if trimmed.is_empty() {
                    track_work.color = None;
                } else {
                    if !is_valid_track_color(trimmed) {
                        return Err(crate::DomainError::InvalidClip(
                            "track color must be #rrggbb".into(),
                        )
                        .into());
                    }
                    track_work.color = Some(trimmed.to_ascii_lowercase());
                }
            }
            session.arrangement.revision = session.arrangement.revision.saturating_add(1);
            Ok(())
        })
    }

    /// Reorders a Track without changing its owned timeline objects.
    pub fn reorder_track(
        &mut self,
        track_id: &TrackId,
        target_index: usize,
    ) -> Result<Arc<CreativeSession>, ApplicationError> {
        self.commit_arrangement(|arrangement| {
            arrangement
                .reorder_track(track_id, target_index)
                .map_err(Into::into)
        })
    }

    /// Adds an already-validated Audio Clip after checking the host asset index.
    pub fn add_audio_clip(
        &mut self,
        clip: AudioClip,
        asset_exists: impl Fn(&crate::domain::asset::AssetId) -> bool,
    ) -> Result<Arc<CreativeSession>, ApplicationError> {
        self.commit_arrangement(|arrangement| {
            arrangement
                .add_audio_clip(clip, asset_exists)
                .map_err(Into::into)
        })
    }

    /// Adds an Audio Asset Clip and returns identities allocated by Core.
    pub fn add_audio_asset_clip_with_created_ids(
        &mut self,
        placement: AudioAssetClipPlacement,
        asset_exists: impl Fn(&crate::domain::asset::AssetId) -> bool,
    ) -> Result<ApplicationMutation, ApplicationError> {
        let mutation = self.commit_arrangement_with_created_ids(|arrangement, created| {
            let track_id = if let Some(track_id) = placement.track_id {
                let track = arrangement
                    .tracks
                    .iter()
                    .find(|track| track.id == track_id)
                    .ok_or_else(|| crate::DomainError::UnknownTrack(track_id.to_string()))?;
                if track.kind != TrackKind::Audio {
                    return Err(ApplicationError::InvalidCommand(
                        "audio clips can only be added to audio tracks".into(),
                    ));
                }
                track_id
            } else if let Some(track) = arrangement
                .tracks
                .iter()
                .find(|track| track.kind == TrackKind::Audio)
            {
                track.id.clone()
            } else {
                let track_id: TrackId = next_typed_id("track");
                arrangement
                    .tracks
                    .push(Track::audio(track_id.clone(), "Audio 1".into()));
                record_created(created, CreatedEntityKind::Tracks, track_id.to_string());
                track_id
            };
            let append_tick = arrangement
                .audio_clips
                .iter()
                .map(|clip| {
                    let duration = arrangement
                        .timebase
                        .duration_to_ticks(clip.start_tick, clip.timeline_duration);
                    clip.start_tick.0.saturating_add(duration)
                })
                .max()
                .unwrap_or(0);
            let clip_id: ClipId = next_typed_id("clip");
            record_created(created, CreatedEntityKind::AudioClips, clip_id.to_string());
            let clip = AudioClip::full_source(
                clip_id,
                placement.name,
                track_id,
                placement.asset_id,
                placement.start_tick.unwrap_or(TimelineTick(append_tick)),
                placement.sample_rate,
                placement.source_frames,
            );
            arrangement
                .add_audio_clip(clip, asset_exists)
                .map_err(Into::into)
        })?;
        Ok(mutation)
    }

    /// Adds an already-validated MIDI Clip.
    pub fn add_midi_clip(
        &mut self,
        clip: MidiClip,
    ) -> Result<Arc<CreativeSession>, ApplicationError> {
        self.commit_arrangement(|arrangement| arrangement.add_midi_clip(clip).map_err(Into::into))
    }

    /// Creates a MIDI Clip on an existing Instrument Track and returns its
    /// Core-allocated identity.
    ///
    /// The Core owns the Clip identity, default name, empty content, and
    /// duration normalization so hosts only submit user intent.
    ///
    /// # Errors
    ///
    /// Returns an error when the track is missing, is not an Instrument Track,
    /// or the resulting Clip cannot be validated or persisted.
    pub fn create_midi_clip_with_created_ids(
        &mut self,
        track_id: &TrackId,
        start_tick: TimelineTick,
        duration_ticks: u64,
        name: Option<String>,
    ) -> Result<ApplicationMutation, ApplicationError> {
        let mut created_entity_ids = CreatedEntityIds::new();
        let session = self.commit_arrangement(|arrangement| {
            let id = create_midi_clip_in_arrangement(
                arrangement,
                track_id,
                start_tick,
                duration_ticks,
                name,
            )?;
            record_created(
                &mut created_entity_ids,
                CreatedEntityKind::MidiClips,
                id.to_string(),
            );
            Ok(())
        })?;
        Ok(ApplicationMutation::new(session, created_entity_ids))
    }

    /// Adds parsed MIDI Asset content to the timeline, creates an Instrument
    /// Track when necessary, and returns the Core-owned identities.
    ///
    /// # Errors
    /// Returns an error when the target Track or MIDI content is invalid, or
    /// when the resulting session cannot be persisted.
    pub fn add_midi_asset_clip_with_created_ids(
        &mut self,
        placement: MidiAssetClipPlacement,
    ) -> Result<ApplicationMutation, ApplicationError> {
        let mutation = self.commit_arrangement_with_created_ids(|arrangement, created| {
            let track_id = if let Some(track_id) = placement.track_id {
                let track = arrangement
                    .tracks
                    .iter()
                    .find(|track| track.id == track_id)
                    .ok_or_else(|| crate::DomainError::UnknownTrack(track_id.to_string()))?;
                if track.kind != TrackKind::Instrument {
                    return Err(ApplicationError::InvalidCommand(
                        "midi clips can only be added to instrument tracks".into(),
                    ));
                }
                track_id
            } else if let Some(track) = arrangement
                .tracks
                .iter()
                .find(|track| track.kind == TrackKind::Instrument)
            {
                track.id.clone()
            } else {
                let track_id: TrackId = next_typed_id("track");
                arrangement
                    .tracks
                    .push(Track::instrument(track_id.clone(), "Instrument 1".into()));
                record_created(created, CreatedEntityKind::Tracks, track_id.to_string());
                track_id
            };
            let mut notes = placement.notes;
            for note in &mut notes {
                note.id = next_id("note");
                record_created(created, CreatedEntityKind::MidiNotes, note.id.clone());
            }
            let mut events = placement.events;
            for event in &mut events {
                event.id = next_id("event");
            }
            let clip_id: ClipId = next_typed_id("midi-clip");
            record_created(created, CreatedEntityKind::MidiClips, clip_id.to_string());
            let clip = MidiClip {
                instrument_control_events: Vec::new(),
                id: clip_id,
                name: placement.name,
                track_id,
                asset_id: Some(placement.asset_id),
                start_tick: placement.start_tick.unwrap_or(TimelineTick(0)),
                duration_ticks: placement.duration_ticks,
                notes,
                events,
                muted: false,
                loop_enabled: false,
                recording_take_id: None,
            };
            arrangement.add_midi_clip(clip).map_err(Into::into)
        })?;
        Ok(mutation)
    }

    /// Replaces the project timebase through the canonical domain operation.
    pub fn update_timebase(
        &mut self,
        timebase: ProjectTimebase,
    ) -> Result<Arc<CreativeSession>, ApplicationError> {
        self.commit(|session, _work| {
            session.settings.mixdown.musical_end_tick = crate::domain::timeline::rescale_tick(
                session.settings.mixdown.musical_end_tick,
                session.arrangement.timebase.ppq,
                timebase.ppq,
            )?;
            session
                .arrangement
                .update_timebase(timebase)
                .map_err(Into::into)
        })
    }

    /// Updates the transport loop range through the canonical domain operation.
    pub fn update_loop_range(
        &mut self,
        enabled: bool,
        start_tick: TimelineTick,
        end_tick: TimelineTick,
    ) -> Result<Arc<CreativeSession>, ApplicationError> {
        self.commit(|_session, work| {
            work.update_loop_range(enabled, start_tick, end_tick)
                .map_err(Into::into)
        })
    }

    /// Updates the transport punch range through the canonical domain operation.
    pub fn update_punch_range(
        &mut self,
        enabled: bool,
        start_tick: TimelineTick,
        end_tick: TimelineTick,
    ) -> Result<Arc<CreativeSession>, ApplicationError> {
        self.commit(|_session, work| {
            work.update_punch_range(enabled, start_tick, end_tick)
                .map_err(Into::into)
        })
    }

    /// Applies a validated Audio Clip patch and commits the result.
    pub fn update_audio_clip(
        &mut self,
        clip_id: &ClipId,
        patch: AudioClipPatch,
    ) -> Result<Arc<CreativeSession>, ApplicationError> {
        self.commit_arrangement(|arrangement| {
            arrangement
                .update_audio_clip(clip_id, patch)
                .map_err(Into::into)
        })
    }

    /// Applies a validated MIDI Clip patch and commits the result.
    pub fn update_midi_clip(
        &mut self,
        clip_id: &ClipId,
        patch: MidiClipPatch,
    ) -> Result<Arc<CreativeSession>, ApplicationError> {
        self.commit_arrangement(|arrangement| {
            arrangement
                .update_midi_clip(clip_id, patch)
                .map_err(Into::into)
        })
    }

    /// Moves Audio Clips as one atomic arrangement edit.
    pub fn move_audio_clips(
        &mut self,
        moves: Vec<AudioClipMove>,
    ) -> Result<Arc<CreativeSession>, ApplicationError> {
        self.commit_arrangement(|arrangement| {
            arrangement.move_audio_clips(moves).map_err(Into::into)
        })
    }

    /// Moves MIDI Clips as one atomic arrangement edit.
    pub fn move_midi_clips(
        &mut self,
        moves: Vec<MidiClipMove>,
    ) -> Result<Arc<CreativeSession>, ApplicationError> {
        self.commit_arrangement(|arrangement| {
            arrangement.move_midi_clips(moves).map_err(Into::into)
        })
    }

    /// Removes selected Audio and MIDI Clips in one atomic edit.
    pub fn remove_timeline_clips(
        &mut self,
        audio_clip_ids: Vec<ClipId>,
        midi_clip_ids: Vec<ClipId>,
    ) -> Result<Arc<CreativeSession>, ApplicationError> {
        self.commit_arrangement(|arrangement| {
            arrangement
                .remove_timeline_clips(&audio_clip_ids, &midi_clip_ids)
                .map_err(Into::into)
        })
    }

    /// Pastes selected Clips and returns the newly allocated Clip IDs.
    pub fn paste_timeline_clips_with_created_ids(
        &mut self,
        audio_clip_ids: Vec<ClipId>,
        midi_clip_ids: Vec<ClipId>,
        start_tick: TimelineTick,
    ) -> Result<ApplicationMutation, ApplicationError> {
        let operation_id = next_id("paste");
        let audio_ids = (0..audio_clip_ids.len())
            .map(|index| {
                ClipId::new(format!("clip:{operation_id}:{index}"))
                    .expect("generated clip id is valid")
            })
            .collect::<Vec<_>>();
        let midi_ids = (0..midi_clip_ids.len())
            .map(|index| {
                ClipId::new(format!("midi-clip:{operation_id}:{index}"))
                    .expect("generated clip id is valid")
            })
            .collect::<Vec<_>>();
        let session = self.commit_arrangement(|arrangement| {
            arrangement
                .paste_timeline_clips(
                    &audio_clip_ids,
                    &midi_clip_ids,
                    &audio_ids,
                    &midi_ids,
                    start_tick,
                )
                .map_err(Into::into)
        })?;
        let mut created_entity_ids = CreatedEntityIds::new();
        if !audio_ids.is_empty() {
            created_entity_ids.insert(
                CreatedEntityKind::AudioClips,
                audio_ids
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>(),
            );
        }
        if !midi_ids.is_empty() {
            created_entity_ids.insert(
                CreatedEntityKind::MidiClips,
                midi_ids.iter().map(ToString::to_string).collect::<Vec<_>>(),
            );
        }
        Ok(ApplicationMutation::new(session, created_entity_ids))
    }

    /// Trims an Audio Clip after the host validates its source length.
    pub fn trim_audio_clip(
        &mut self,
        clip_id: &ClipId,
        start_tick: TimelineTick,
        source_range: FrameRange,
        source_frames: u64,
    ) -> Result<Arc<CreativeSession>, ApplicationError> {
        self.commit_arrangement(|arrangement| {
            arrangement
                .trim_audio_clip(clip_id, start_tick, source_range, source_frames)
                .map_err(Into::into)
        })
    }

    /// Splits an Audio Clip and returns the newly created right-hand Clip ID.
    pub fn split_audio_clip_with_created_ids(
        &mut self,
        clip_id: &ClipId,
        split_tick: TimelineTick,
    ) -> Result<ApplicationMutation, ApplicationError> {
        let right_id: ClipId = next_typed_id("clip:split");
        let session = self.commit_arrangement(|arrangement| {
            arrangement
                .split_audio_clip(clip_id, split_tick, right_id.clone())
                .map_err(Into::into)
        })?;
        Ok(ApplicationMutation::one(
            session,
            CreatedEntityKind::AudioClips,
            right_id.to_string(),
        ))
    }

    /// Duplicates an Audio Clip and returns its new Clip ID.
    pub fn duplicate_audio_clip_with_created_ids(
        &mut self,
        clip_id: &ClipId,
    ) -> Result<ApplicationMutation, ApplicationError> {
        let duplicate_id: ClipId = next_typed_id("clip:duplicate");
        let session = self.commit_arrangement(|arrangement| {
            arrangement
                .duplicate_audio_clip(clip_id, duplicate_id.clone())
                .map_err(Into::into)
        })?;
        Ok(ApplicationMutation::one(
            session,
            CreatedEntityKind::AudioClips,
            duplicate_id.to_string(),
        ))
    }

    /// Trims a MIDI Clip and its contained notes/events.
    pub fn trim_midi_clip(
        &mut self,
        clip_id: &ClipId,
        start_tick: TimelineTick,
        duration_ticks: u64,
    ) -> Result<Arc<CreativeSession>, ApplicationError> {
        self.commit_arrangement(|arrangement| {
            arrangement
                .trim_midi_clip(clip_id, start_tick, duration_ticks)
                .map_err(Into::into)
        })
    }

    /// Merges contiguous audio clips as one undoable edit.
    ///
    /// # Errors
    /// Returns an error if the clips cannot be merged or committed.
    pub fn merge_audio_clips(
        &mut self,
        first_id: &ClipId,
        second_id: &ClipId,
    ) -> Result<Arc<CreativeSession>, ApplicationError> {
        self.commit_arrangement(|arrangement| {
            arrangement
                .merge_audio_clips(first_id, second_id)
                .map_err(Into::into)
        })
    }

    /// Merges two adjacent MIDI clips as one undoable edit.
    ///
    /// # Errors
    /// Returns an error if the clips cannot be merged or committed.
    pub fn merge_midi_clips(
        &mut self,
        first_id: &ClipId,
        second_id: &ClipId,
    ) -> Result<Arc<CreativeSession>, ApplicationError> {
        self.commit_arrangement(|arrangement| {
            arrangement
                .merge_midi_clips(first_id, second_id)
                .map_err(Into::into)
        })
    }

    /// Splits a MIDI Clip and returns the newly created right-hand Clip ID.
    pub fn split_midi_clip_with_created_ids(
        &mut self,
        clip_id: &ClipId,
        split_tick: TimelineTick,
    ) -> Result<ApplicationMutation, ApplicationError> {
        let right_id: ClipId = next_typed_id("midi-clip:split");
        let session = self.commit_arrangement(|arrangement| {
            arrangement
                .split_midi_clip(clip_id, split_tick, right_id.clone())
                .map_err(Into::into)
        })?;
        Ok(ApplicationMutation::one(
            session,
            CreatedEntityKind::MidiClips,
            right_id.to_string(),
        ))
    }

    /// Duplicates a MIDI Clip and returns its new Clip ID.
    pub fn duplicate_midi_clip_with_created_ids(
        &mut self,
        clip_id: &ClipId,
    ) -> Result<ApplicationMutation, ApplicationError> {
        let duplicate_id: ClipId = next_typed_id("midi-clip:duplicate");
        let session = self.commit_arrangement(|arrangement| {
            arrangement
                .duplicate_midi_clip(clip_id, duplicate_id.clone())
                .map_err(Into::into)
        })?;
        Ok(ApplicationMutation::one(
            session,
            CreatedEntityKind::MidiClips,
            duplicate_id.to_string(),
        ))
    }

    /// Inserts multiple MIDI notes as one atomic edit and returns their
    /// Core-allocated identities.
    ///
    /// # Errors
    ///
    /// Returns an error for an empty input, invalid MIDI values, an unknown
    /// Clip, or a note that would make the Clip invalid.
    pub fn insert_midi_notes_with_created_ids(
        &mut self,
        clip_id: &ClipId,
        inputs: Vec<MidiNoteInput>,
    ) -> Result<ApplicationMutation, ApplicationError> {
        if inputs.is_empty() {
            return Err(ApplicationError::InvalidCommand(
                "at least one midi note is required".into(),
            ));
        }
        for input in &inputs {
            if input.pitch > crate::MIDI_DATA_MAX {
                return Err(ApplicationError::InvalidCommand(
                    "midi pitch must be between 0 and 127".into(),
                ));
            }
            if !(crate::MIDI_VELOCITY_MIN..=crate::MIDI_DATA_MAX).contains(&input.velocity) {
                return Err(ApplicationError::InvalidCommand(
                    "midi velocity must be between 1 and 127".into(),
                ));
            }
            if !(1..=16).contains(&input.channel) {
                return Err(ApplicationError::InvalidCommand(
                    "midi channel must be between 1 and 16".into(),
                ));
            }
            if input.duration_ticks == 0 {
                return Err(ApplicationError::InvalidCommand(
                    "midi note duration must be positive".into(),
                ));
            }
        }
        let notes = inputs
            .into_iter()
            .map(|input| MidiNote {
                lyric: input.lyric,
                id: next_id("note"),
                note: input.pitch,
                start_tick: input.start_tick,
                duration_ticks: input.duration_ticks,
                velocity: input.velocity,
                channel: input.channel,
            })
            .collect::<Vec<_>>();
        let ids = notes.iter().map(|note| note.id.clone()).collect::<Vec<_>>();
        let session = self.commit_arrangement(|arrangement| {
            arrangement
                .insert_midi_notes(clip_id, notes)
                .map_err(Into::into)
        })?;
        let mut created_entity_ids = CreatedEntityIds::new();
        created_entity_ids.insert(CreatedEntityKind::MidiNotes, ids);
        Ok(ApplicationMutation::new(session, created_entity_ids))
    }

    /// Applies one atomic set of updates to notes in a MIDI clip.
    pub fn update_midi_notes(
        &mut self,
        clip_id: &ClipId,
        updates: Vec<MidiNoteUpdate>,
    ) -> Result<Arc<CreativeSession>, ApplicationError> {
        if updates.is_empty() {
            return Err(ApplicationError::InvalidCommand(
                "at least one midi note update is required".into(),
            ));
        }
        let unique_ids = updates
            .iter()
            .map(|update| update.note_id.as_str())
            .collect::<HashSet<_>>();
        if unique_ids.len() != updates.len() {
            return Err(ApplicationError::InvalidCommand(
                "each midi note may be updated only once per operation".into(),
            ));
        }
        self.commit_arrangement(|arrangement| {
            let index = arrangement
                .midi_clips
                .iter()
                .position(|clip| clip.id == *clip_id)
                .ok_or_else(|| {
                    crate::DomainError::InvalidClip(format!(
                        "midi clip '{clip_id}' is not registered"
                    ))
                })?;
            let mut candidate = arrangement.midi_clips[index].clone();
            for update in updates {
                let note = candidate
                    .notes
                    .iter_mut()
                    .find(|note| note.id == update.note_id)
                    .ok_or_else(|| {
                        crate::DomainError::InvalidClip(format!(
                            "midi note '{}' is not registered",
                            update.note_id
                        ))
                    })?;
                if let Some(lyric) = update.patch.lyric {
                    note.lyric = lyric;
                }
                if let Some(pitch) = update.patch.note {
                    note.note = pitch;
                }
                if let Some(start_tick) = update.patch.start_tick {
                    note.start_tick = start_tick;
                }
                if let Some(duration_ticks) = update.patch.duration_ticks {
                    if duration_ticks == 0 {
                        return Err(ApplicationError::InvalidCommand(
                            "midi note duration must be positive".into(),
                        ));
                    }
                    note.duration_ticks = duration_ticks;
                }
                if let Some(velocity) = update.patch.velocity {
                    note.velocity = velocity;
                }
                if let Some(channel) = update.patch.channel {
                    if !(1..=16).contains(&channel) {
                        return Err(ApplicationError::InvalidCommand(
                            "midi channel must be between 1 and 16".into(),
                        ));
                    }
                    note.channel = channel;
                }
            }
            let track = arrangement
                .tracks
                .iter()
                .find(|track| track.id == candidate.track_id);
            candidate
                .validate_and_normalize(track)
                .map_err(crate::DomainError::InvalidClip)?;
            arrangement.midi_clips[index] = candidate;
            arrangement.revision = arrangement.revision.saturating_add(1);
            Ok(())
        })
    }

    /// Removes one MIDI note from an existing MIDI clip.
    pub fn remove_midi_note(
        &mut self,
        clip_id: &ClipId,
        note_id: &str,
    ) -> Result<Arc<CreativeSession>, ApplicationError> {
        self.commit_arrangement(|arrangement| {
            let clip = arrangement
                .midi_clips
                .iter_mut()
                .find(|clip| clip.id == *clip_id)
                .ok_or_else(|| {
                    crate::DomainError::InvalidClip(format!(
                        "midi clip '{clip_id}' is not registered"
                    ))
                })?;
            let before = clip.notes.len();
            clip.notes.retain(|note| note.id != note_id);
            if clip.notes.len() == before {
                return Err(crate::DomainError::InvalidClip(format!(
                    "midi note '{note_id}' is not registered"
                ))
                .into());
            }
            arrangement.revision = arrangement.revision.saturating_add(1);
            Ok(())
        })
    }

    /// Removes multiple MIDI notes as one atomic edit.
    ///
    /// # Errors
    ///
    /// Returns an error for an empty selection, an unknown Clip, or a missing
    /// Note ID.
    pub fn remove_midi_notes(
        &mut self,
        clip_id: &ClipId,
        note_ids: Vec<String>,
    ) -> Result<Arc<CreativeSession>, ApplicationError> {
        self.commit_arrangement(|arrangement| {
            arrangement
                .remove_midi_notes(clip_id, &note_ids)
                .map_err(Into::into)
        })
    }

    /// Clears all notes from a MIDI Clip without changing its placement,
    /// duration, or other MIDI events.
    ///
    /// # Errors
    ///
    /// Returns an error when the Clip is unknown or persistence fails.
    pub fn clear_midi_notes(
        &mut self,
        clip_id: &ClipId,
    ) -> Result<Arc<CreativeSession>, ApplicationError> {
        self.commit_arrangement(|arrangement| {
            arrangement.clear_midi_notes(clip_id).map_err(Into::into)
        })
    }

    /// Transposes and velocity-offsets MIDI notes in a clip.
    ///
    /// When `note_ids` is non-empty only those notes are touched. When empty
    /// all notes in the clip are transformed. Pitch is clamped to
    /// `0..=127` and velocity to `1..=127`.
    pub fn transform_midi_notes(
        &mut self,
        clip_id: &ClipId,
        note_ids: Vec<String>,
        transpose_semitones: i16,
        velocity_offset: i16,
    ) -> Result<Arc<CreativeSession>, ApplicationError> {
        self.commit_arrangement(|arrangement| {
            let clip = arrangement
                .midi_clips
                .iter_mut()
                .find(|clip| clip.id == *clip_id)
                .ok_or_else(|| {
                    crate::DomainError::InvalidClip(format!(
                        "midi clip '{clip_id}' is not registered"
                    ))
                })?;
            if clip.notes.is_empty() {
                return Err(crate::DomainError::InvalidClip(
                    "midi clip has no notes to transform".into(),
                )
                .into());
            }
            if transpose_semitones == 0 && velocity_offset == 0 {
                return Err(crate::ApplicationError::InvalidCommand(
                    "transform requires a non-zero transpose or velocity offset".into(),
                ));
            }
            use std::collections::HashSet;
            let targets: HashSet<&str> = note_ids.iter().map(String::as_str).collect();
            if !targets.is_empty() {
                let known: HashSet<&str> = clip.notes.iter().map(|note| note.id.as_str()).collect();
                for id in &note_ids {
                    if !known.contains(id.as_str()) {
                        return Err(crate::DomainError::InvalidClip(format!(
                            "midi note '{id}' is not registered"
                        ))
                        .into());
                    }
                }
            }
            for note in clip.notes.iter_mut() {
                if !targets.is_empty() && !targets.contains(note.id.as_str()) {
                    continue;
                }
                let next_pitch = (note.note as i16 + transpose_semitones)
                    .clamp(0, i16::from(crate::MIDI_DATA_MAX))
                    as u8;
                let next_velocity = (note.velocity as i16 + velocity_offset).clamp(
                    i16::from(crate::MIDI_VELOCITY_MIN),
                    i16::from(crate::MIDI_DATA_MAX),
                ) as u8;
                note.note = next_pitch;
                note.velocity = next_velocity;
            }
            arrangement.revision = arrangement.revision.saturating_add(1);
            Ok(())
        })
    }

    /// Quantizes selected MIDI notes to a positive grid.
    pub fn quantize_midi_notes(
        &mut self,
        clip_id: &ClipId,
        note_ids: Vec<String>,
        grid_ticks: u64,
    ) -> Result<Arc<CreativeSession>, ApplicationError> {
        self.commit_arrangement(|arrangement| {
            arrangement
                .quantize_midi_notes(clip_id, &note_ids, grid_ticks)
                .map_err(Into::into)
        })
    }

    /// Duplicates MIDI notes and returns all newly allocated Note IDs.
    pub fn duplicate_midi_notes_with_created_ids(
        &mut self,
        clip_id: &ClipId,
        note_ids: Vec<String>,
        offset_ticks: u64,
    ) -> Result<ApplicationMutation, ApplicationError> {
        let mut created_ids = Vec::new();
        let session = self.commit_arrangement(|arrangement| {
            arrangement
                .duplicate_midi_notes(clip_id, &note_ids, offset_ticks)
                .map(|ids| created_ids = ids)
                .map_err(Into::into)
        })?;
        let mut created_entity_ids = CreatedEntityIds::new();
        created_entity_ids.insert(CreatedEntityKind::MidiNotes, created_ids);
        Ok(ApplicationMutation::new(session, created_entity_ids))
    }

    /// Adds a timeline marker and returns its Core-allocated identity.
    pub fn add_marker_with_created_ids(
        &mut self,
        tick: TimelineTick,
        name: String,
    ) -> Result<ApplicationMutation, ApplicationError> {
        let id = next_id("marker");
        let session = self.commit(|_session, work| {
            let name = name.trim().chars().take(80).collect::<String>();
            work.markers.push(Marker {
                id: id.clone(),
                name: if name.is_empty() {
                    "Marker".into()
                } else {
                    name
                },
                tick: tick.0,
            });
            Ok(())
        })?;
        Ok(ApplicationMutation::one(
            session,
            CreatedEntityKind::Markers,
            id,
        ))
    }

    /// Updates one timeline marker.
    pub fn update_marker(
        &mut self,
        marker_id: &str,
        patch: MarkerPatch,
    ) -> Result<Arc<CreativeSession>, ApplicationError> {
        self.commit(|_session, work| {
            let marker = work
                .markers
                .iter_mut()
                .find(|marker| marker.id == marker_id)
                .ok_or_else(|| {
                    crate::DomainError::InvalidClip(format!(
                        "marker '{marker_id}' is not registered"
                    ))
                })?;
            if let Some(name) = patch.name {
                let name = name.trim().chars().take(80).collect::<String>();
                if !name.is_empty() {
                    marker.name = name;
                }
            }
            if let Some(tick) = patch.tick {
                marker.tick = tick.0;
            }
            Ok(())
        })
    }

    /// Removes one timeline marker.
    pub fn remove_marker(
        &mut self,
        marker_id: &str,
    ) -> Result<Arc<CreativeSession>, ApplicationError> {
        self.commit(|_session, work| {
            let before = work.markers.len();
            work.markers.retain(|marker| marker.id != marker_id);
            if work.markers.len() == before {
                return Err(crate::DomainError::InvalidClip(format!(
                    "marker '{marker_id}' is not registered"
                ))
                .into());
            }
            Ok(())
        })
    }

    /// Applies a crossfade between two neighboring Audio Clips.
    pub fn crossfade_audio_clips(
        &mut self,
        first_id: &ClipId,
        second_id: &ClipId,
    ) -> Result<Arc<CreativeSession>, ApplicationError> {
        self.commit_arrangement(|arrangement| {
            arrangement
                .crossfade_audio_clips(first_id, second_id)
                .map_err(Into::into)
        })
    }
}

pub(super) fn create_midi_clip_in_arrangement(
    arrangement: &mut Arrangement,
    track_id: &TrackId,
    start_tick: TimelineTick,
    duration_ticks: u64,
    name: Option<String>,
) -> Result<ClipId, ApplicationError> {
    let id: ClipId = next_typed_id("midi-clip");
    arrangement
        .add_midi_clip(MidiClip {
            instrument_control_events: Vec::new(),
            id: id.clone(),
            name: normalize_midi_clip_name(name),
            track_id: track_id.clone(),
            asset_id: None,
            start_tick,
            duration_ticks,
            notes: Vec::new(),
            events: Vec::new(),
            muted: false,
            loop_enabled: false,
            recording_take_id: None,
        })
        .map_err(Into::into)
        .map(|()| id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{MemoryStorage, clip_id, commit_source, take_id, track_id};

    #[test]
    fn audio_merge_commits_once_and_preserves_state_on_storage_failure() {
        let storage = MemoryStorage::default();
        let mut session = CreativeSession::new(1);
        session
            .arrangement
            .tracks
            .push(Track::audio(track_id("audio"), "Audio".into()));
        session.arrangement.audio_clips.push(AudioClip::full_source(
            clip_id("left"),
            "Clip".into(),
            track_id("audio"),
            crate::domain::asset::mint_asset_id(),
            TimelineTick(0),
            48_000,
            96_000,
        ));
        session
            .arrangement
            .split_audio_clip(&clip_id("left"), TimelineTick(1920), clip_id("right"))
            .unwrap();
        let mut core = crate::test_support::app_core(session.clone());
        storage.set_failing(true);

        assert!(
            core.application(&storage, commit_source())
                .merge_audio_clips(&clip_id("left"), &clip_id("right"))
                .is_err()
        );
        assert_eq!(core.canonical_state().sequence, 0);
        assert_eq!(core.canonical_state().session, session);
        storage.set_failing(false);
        core.application(&storage, commit_source())
            .merge_audio_clips(&clip_id("left"), &clip_id("right"))
            .unwrap();

        assert_eq!(core.canonical_state().sequence, 1);
        assert_eq!(
            core.canonical_state().session.arrangement.audio_clips.len(),
            1
        );
        let undone = core.undo(&storage).unwrap();
        assert_eq!(
            undone.arrangement.audio_clips,
            session.arrangement.audio_clips
        );
        let redone = core.redo(&storage).unwrap();
        assert_eq!(redone.arrangement.audio_clips.len(), 1);
    }

    #[test]
    fn duplicating_a_track_detaches_the_copied_clips_from_recording_takes() {
        // Arrange
        let mut session = CreativeSession::new(1);
        session
            .arrangement
            .tracks
            .push(Track::audio(track_id("track:audio"), "Audio".into()));
        session
            .arrangement
            .tracks
            .push(Track::instrument(track_id("track:keys"), "Keys".into()));
        let mut audio_clip = AudioClip::full_source(
            clip_id("clip:audio"),
            "Audio".into(),
            track_id("track:audio"),
            crate::domain::asset::mint_asset_id(),
            TimelineTick(0),
            48_000,
            480,
        );
        audio_clip.recording_take_id = Some(take_id("take:audio"));
        session.arrangement.audio_clips.push(audio_clip);
        session.arrangement.midi_clips.push(MidiClip {
            instrument_control_events: Vec::new(),
            id: clip_id("clip:midi"),
            name: "MIDI".into(),
            track_id: track_id("track:keys"),
            asset_id: None,
            start_tick: TimelineTick(0),
            duration_ticks: 960,
            notes: Vec::new(),
            events: Vec::new(),
            muted: false,
            loop_enabled: false,
            recording_take_id: Some(take_id("take:midi")),
        });
        let storage = MemoryStorage::default();
        let mut core = crate::test_support::app_core(session);

        // Act
        for source_id in ["track:audio", "track:keys"] {
            core.application(&storage, commit_source())
                .duplicate_track_with_created_ids(&track_id(source_id))
                .unwrap();
        }

        // Assert
        let session = core.canonical_state().session;
        let audio_copy = session
            .arrangement
            .audio_clips
            .iter()
            .find(|clip| clip.id != clip_id("clip:audio"))
            .unwrap();
        let midi_copy = session
            .arrangement
            .midi_clips
            .iter()
            .find(|clip| clip.id != clip_id("clip:midi"))
            .unwrap();
        assert_eq!(audio_copy.recording_take_id, None);
        assert_eq!(midi_copy.recording_take_id, None);
        assert_eq!(
            session
                .arrangement
                .audio_clips
                .iter()
                .find(|clip| clip.id == clip_id("clip:audio"))
                .unwrap()
                .recording_take_id,
            Some(take_id("take:audio"))
        );
    }
}
