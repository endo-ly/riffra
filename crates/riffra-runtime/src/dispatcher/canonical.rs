//! Execution of canonical commands.

use super::{DispatchError, HostDispatcher};
use riffra_api::output::TrackSummary;
use riffra_api::output::{
    HistoryList, InstrumentMidiInspection, MixdownView, MixerView, mix_bus_views,
};
use riffra_api::params::{HistoryDiffParams, NamedRevision, RevisionRef};
use riffra_api::{CanonicalCommand, ControlOutput};
use riffra_core::ProjectStorage;
use riffra_core::application::{
    ChordVoicingInput, HarmonyEventPatch, HarmonyRealizeSelection, MarkerPatch, MidiNoteUpdate,
    MusicalMidiNotePatch, MusicalNoteListRequest, MusicalNoteScope, MusicalNoteTransformRequest,
    SessionSettingsPatch, inspect_canonical_state,
};
use riffra_core::{
    AutomationInterpolation, AutomationLane, AutomationTarget, CanonicalState, CreativeSession,
    HistoryIndex, MidiInputRoute, RevisionMeta, RevisionNumber, TimelineTick, TrackPatch,
};

impl HostDispatcher<'_> {
    pub(super) fn run_read_canonical(
        &self,
        command: CanonicalCommand,
        canonical: &CanonicalState,
        history: &HistoryIndex,
    ) -> Result<ControlOutput, DispatchError> {
        let session = &canonical.session;
        let timebase = session.arrangement.timebase.clone();
        match command {
            CanonicalCommand::MixerGet(_) => Ok(ControlOutput::Mixer(MixerView::new(
                &session.arrangement.mixer,
                &canonical.work,
            ))),
            CanonicalCommand::MixBusList(_) => Ok(ControlOutput::MixBuses(mix_bus_views(
                &session.arrangement.mixer.buses,
                &canonical.work,
            ))),
            CanonicalCommand::SendList(_) => Ok(ControlOutput::Sends(
                session.arrangement.mixer.sends.clone(),
            )),
            CanonicalCommand::SidechainSendList(_) => Ok(ControlOutput::SidechainSends(
                session.arrangement.mixer.sidechain_sends.clone(),
            )),
            CanonicalCommand::MixdownGet(_) => Ok(ControlOutput::Mixdown(MixdownView::new(
                &session.settings.mixdown,
                &canonical.work.render,
            ))),
            CanonicalCommand::InstrumentEventList(params) => {
                let clip = session
                    .arrangement
                    .midi_clips
                    .iter()
                    .find(|clip| clip.id == params.clip_id)
                    .ok_or_else(|| DispatchError::invalid_request("midi clip was not found"))?;
                Ok(ControlOutput::InstrumentEvents(
                    clip.instrument_control_events.clone(),
                ))
            }
            CanonicalCommand::InstrumentMidiGet(params) => {
                let track = session
                    .arrangement
                    .tracks
                    .iter()
                    .find(|track| track.id == params.track_id)
                    .ok_or_else(|| DispatchError::invalid_request("track was not found"))?;
                if track.kind != riffra_core::TrackKind::Instrument {
                    return Err(DispatchError::invalid_request(
                        "instrument MIDI settings require an instrument track",
                    ));
                }
                let settings = track
                    .instrument
                    .as_ref()
                    .map(|instrument| instrument.midi.clone())
                    .unwrap_or_default();
                let warnings = settings.warnings(&track.id, &session.arrangement.midi_clips);
                Ok(ControlOutput::InstrumentMidi(InstrumentMidiInspection {
                    track_id: track.id.clone(),
                    instrument_id: track
                        .instrument
                        .as_ref()
                        .map(|instrument| instrument.id.clone()),
                    settings,
                    warnings,
                }))
            }
            CanonicalCommand::SessionGet(_) => Ok(ControlOutput::Session(
                crate::client_state::session_view(canonical, &self.plugin_state_hasher),
            )),
            CanonicalCommand::SessionInspect(query) => Ok(ControlOutput::SessionInspection(
                inspect_canonical_state(canonical, query)
                    .map_err(|error| DispatchError::invalid_request(error.to_string()))?,
            )),
            CanonicalCommand::HistoryList(_) => Ok(ControlOutput::HistoryList(HistoryList {
                entries: history.entries.clone(),
                head: history.head().number,
                score_base: history.score_base.clone(),
            })),
            CanonicalCommand::HistoryDiff(params) => {
                let (from, to) = resolve_revisions(history, &params)?;
                let from_session = self.revision_session(canonical, &from)?;
                let to_session = self.revision_session(canonical, &to)?;
                Ok(ControlOutput::HistoryDiff(
                    riffra_score::score_yaml::locate::history_diff(
                        from,
                        &from_session,
                        to,
                        &to_session,
                    )
                    .map_err(|error| DispatchError::CommandFailed(error.to_string()))?,
                ))
            }
            CanonicalCommand::TrackList(_) => {
                let plugin_state_hashes =
                    crate::client_state::plugin_state_hashes(session, &self.plugin_state_hasher);
                Ok(ControlOutput::Tracks(
                    session
                        .arrangement
                        .tracks
                        .iter()
                        .map(|track| {
                            TrackSummary::from_track(
                                track,
                                canonical.work.track(&track.id),
                                &plugin_state_hashes,
                            )
                        })
                        .collect(),
                ))
            }
            CanonicalCommand::TimebaseGetMap(_) => Ok(ControlOutput::Timebase(timebase)),
            CanonicalCommand::AutomationGet(params) => Ok(ControlOutput::AutomationLanes(
                automation_lane(session, params.target)?,
            )),
            CanonicalCommand::AutomationEvaluate(params) => Ok(
                ControlOutput::AutomationEvaluation(super::automation::evaluate(session, params)?),
            ),
            CanonicalCommand::AutomationList(params) => Ok(ControlOutput::AutomationLanes(
                automation_lanes(session, params.owner)?,
            )),
            CanonicalCommand::AudioClipList(_) => Ok(ControlOutput::AudioClips(
                session.arrangement.audio_clips.clone(),
            )),
            CanonicalCommand::MidiClipList(_) => Ok(ControlOutput::MidiClips(
                session.arrangement.midi_clips.clone(),
            )),
            CanonicalCommand::MusicNoteList(params) => Ok(ControlOutput::MusicNotes(
                riffra_core::application::list_musical_notes(
                    session,
                    MusicalNoteListRequest {
                        scope: MusicalNoteScope {
                            clip_id: params.clip_id,
                            track_id: params.track_id,
                        },
                        start: params.start,
                        end: params.end,
                        include_ids: params.include_ids,
                        raw: params.raw,
                    },
                )?,
            )),
            CanonicalCommand::MusicNoteGet(params) => Ok(ControlOutput::MusicNote(
                riffra_core::application::get_musical_note(
                    session,
                    &params.clip_id,
                    &params.note_id,
                )?,
            )),
            CanonicalCommand::MusicHarmonyResolve(params) => Ok(ControlOutput::HarmonyChord(
                riffra_core::application::resolve_harmony_chord(&params.chord)
                    .map_err(riffra_core::ApplicationError::from)?,
            )),
            CanonicalCommand::MusicHarmonyList(_) => Ok(ControlOutput::HarmonyEvents(
                riffra_core::application::list_harmony_events(session)?,
            )),
            CanonicalCommand::MusicPhrasePreview(params) => {
                self.phrase_preview(session, timebase, params)
            }
            CanonicalCommand::MusicRegionList(_) => Ok(ControlOutput::Regions(
                riffra_core::application::list_regions(session)?,
            )),
            CanonicalCommand::AssetImportMidi(params) => Ok(ControlOutput::AssetId(
                crate::asset::application::import_midi_asset(
                    self.library(),
                    &params.path.to_string_lossy(),
                    params.name.as_deref(),
                )?,
            )),
            CanonicalCommand::ScoreValidate(params) => Ok(ControlOutput::ScoreValidation(
                riffra_score::score_yaml::import::validate(
                    &params.path,
                    &params.bindings,
                    self.library(),
                    &self.built_in_instruments,
                    &self.engine,
                    &self.sonalloy,
                ),
            )),
            CanonicalCommand::ScoreInspect(params) => Ok(ControlOutput::ScoreInspection(
                riffra_score::score_yaml::import::inspect(
                    &params.path,
                    &params.bindings,
                    params.events,
                    self.library(),
                    &self.built_in_instruments,
                    &self.engine,
                    &self.sonalloy,
                )
                .map_err(|error| {
                    DispatchError::invalid_request_with_details(error.message, error.details)
                })?,
            )),
            CanonicalCommand::ScoreSpec(params) => Ok(ControlOutput::ScoreSpec(
                riffra_score::score::spec::get(params.topic),
            )),
            CanonicalCommand::InstrumentList(_) => self.list_instruments(),
            CanonicalCommand::InstrumentSave(params) => self.save_instrument(params),
            CanonicalCommand::InstrumentExport(params) => self.export_instrument(params),
            _ => Err(DispatchError::invalid_request(
                "command is not a canonical read",
            )),
        }
    }

    fn sidechain_capability(
        &self,
        owner: &riffra_core::EffectOwner,
        device_id: &riffra_core::DeviceId,
        plugin_path: &str,
    ) -> Result<riffra_api::output::DeviceSidechainCapability, DispatchError> {
        if let Some(audio) = self.audio
            && let Ok(inspection) = audio.inspect_device(owner, device_id)
        {
            return Ok(inspection.capabilities.sidechain);
        }
        riffra_catalog::plugins::validation::probe_sidechain_capability(
            &self.engine,
            std::path::Path::new(plugin_path),
        )
        .map_err(|error| {
            DispatchError::invalid_request(format!(
                "sidechain target '{device_id}' capability is unknown; verification failed: {error}"
            ))
        })
    }

    fn validate_sidechain_activation(
        &self,
        command: &CanonicalCommand,
        canonical: &CanonicalState,
    ) -> Result<(), DispatchError> {
        let Some(target_device_id) = sidechain_target_to_activate(command, canonical) else {
            return Ok(());
        };
        let arrangement = &canonical.session.arrangement;
        let Some(owner) = arrangement.device_owner(&target_device_id) else {
            return Ok(());
        };
        let Ok(riffra_core::DeviceRef::Effect(effect)) =
            arrangement.device(&owner, &target_device_id)
        else {
            return Ok(());
        };
        let Some(plugin) = effect.as_vst3() else {
            return Ok(());
        };
        if plugin.disabled_placeholder {
            return Err(DispatchError::invalid_request(format!(
                "sidechain target '{target_device_id}' is not an available effect"
            )));
        }
        let capability = match self.sidechain_capability_override.clone() {
            Some(capability) => capability,
            None => self.sidechain_capability(&owner, &target_device_id, &plugin.path)?,
        };
        if capability.mono || capability.stereo {
            return Ok(());
        }
        Err(DispatchError::invalid_request(format!(
            "sidechain target '{target_device_id}' does not support mono or stereo auxiliary input"
        )))
    }

    pub(super) fn run_canonical<S: riffra_core::ProjectStorage + ?Sized>(
        &self,
        application: &mut riffra_core::application::Application<'_, S>,
        command: CanonicalCommand,
        canonical: &CanonicalState,
    ) -> Result<ControlOutput, DispatchError> {
        self.validate_sidechain_activation(&command, canonical)?;
        let timebase = canonical.session.arrangement.timebase.clone();
        let tick = |position| {
            timebase
                .musical_position_to_tick(position)
                .map_err(|error| DispatchError::invalid_request(error.to_string()))
        };
        match command {
            CanonicalCommand::MixBusAdd(params) => self.created(
                application.add_mix_bus_with_created_ids(params.name, params.kind)?,
                application,
            ),
            CanonicalCommand::MixBusUpdate(params) => self.edited(
                application.update_mix_bus(&params.bus_id, params.patch)?,
                application,
            ),
            CanonicalCommand::MixBusRemove(params) => {
                self.edited(application.remove_mix_bus(&params.bus_id)?, application)
            }
            CanonicalCommand::TrackOutputSet(params) => self.edited(
                application.set_track_output(&params.track_id, params.bus_id)?,
                application,
            ),
            CanonicalCommand::SendAdd(params) => self.created(
                application.add_send_with_created_ids(
                    params.track_id,
                    params.return_bus_id,
                    params.level_db,
                    params.position,
                )?,
                application,
            ),
            CanonicalCommand::SendUpdate(params) => self.edited(
                application.update_send(&params.send_id, params.patch)?,
                application,
            ),
            CanonicalCommand::SendRemove(params) => {
                self.edited(application.remove_send(&params.send_id)?, application)
            }
            CanonicalCommand::SidechainSendAdd(params) => self.created(
                application.add_sidechain_send_with_created_ids(
                    params.source_track_id,
                    params.target_device_id,
                    params.level_db,
                    params.position,
                )?,
                application,
            ),
            CanonicalCommand::SidechainSendUpdate(params) => self.edited(
                application.update_sidechain_send(&params.sidechain_send_id, params.patch)?,
                application,
            ),
            CanonicalCommand::SidechainSendRemove(params) => self.edited(
                application.remove_sidechain_send(&params.sidechain_send_id)?,
                application,
            ),
            CanonicalCommand::MixdownSet(patch) => self.edited(
                application.update_session_settings(SessionSettingsPatch {
                    mixdown: Some(riffra_core::application::MixdownSettingsPatch {
                        musical_end_tick: patch.musical_end_tick,
                        fade_out_seconds: patch.fade_out_seconds,
                        mastering: patch.mastering,
                    }),
                    render: Some(riffra_core::application::RenderConditionsPatch {
                        tail_seconds: patch.tail_seconds,
                        sample_rate: patch.sample_rate,
                        block_size: patch.block_size,
                    }),
                    ..Default::default()
                })?,
                application,
            ),
            CanonicalCommand::TrackExternalAudioInputSet(params) => self.edited(
                application.update_track(
                    &params.track_id,
                    TrackPatch {
                        external_audio_source_track_ids: Some(params.source_track_ids),
                        ..Default::default()
                    },
                )?,
                application,
            ),
            CanonicalCommand::TrackExternalAudioInputClear(params) => self.edited(
                application.update_track(
                    &params.track_id,
                    TrackPatch {
                        external_audio_source_track_ids: Some(Vec::new()),
                        ..Default::default()
                    },
                )?,
                application,
            ),
            command @ (CanonicalCommand::InstrumentEventAdd(_)
            | CanonicalCommand::InstrumentEventSet(_)
            | CanonicalCommand::InstrumentEventUpdate(_)
            | CanonicalCommand::InstrumentEventRemove(_)) => {
                let clip_id = match &command {
                    CanonicalCommand::InstrumentEventAdd(params) => &params.clip_id,
                    CanonicalCommand::InstrumentEventSet(params) => &params.clip_id,
                    CanonicalCommand::InstrumentEventUpdate(params) => &params.clip_id,
                    CanonicalCommand::InstrumentEventRemove(params) => &params.clip_id,
                    _ => unreachable!(),
                }
                .clone();
                let mut events = canonical
                    .session
                    .arrangement
                    .midi_clips
                    .iter()
                    .find(|clip| clip.id == clip_id)
                    .ok_or_else(|| DispatchError::invalid_request("midi clip was not found"))?
                    .instrument_control_events
                    .clone();
                match command {
                    CanonicalCommand::InstrumentEventAdd(params) => {
                        let source_order = events
                            .iter()
                            .map(|event| event.source_order)
                            .max()
                            .map(|order| order.checked_add(1))
                            .unwrap_or(Some(0))
                            .ok_or_else(|| {
                                DispatchError::invalid_request("instrument event order overflow")
                            })?;
                        events.push(riffra_core::InstrumentControlEvent {
                            id: riffra_core::new_instance_id(),
                            tick: TimelineTick(params.tick),
                            source_order,
                            kind: params.kind,
                        });
                    }
                    CanonicalCommand::InstrumentEventSet(params) => events = params.events,
                    CanonicalCommand::InstrumentEventUpdate(params) => {
                        let event = events
                            .iter_mut()
                            .find(|event| event.id == params.event.id)
                            .ok_or_else(|| {
                                DispatchError::invalid_request("instrument event was not found")
                            })?;
                        *event = params.event;
                    }
                    CanonicalCommand::InstrumentEventRemove(params) => {
                        let index = events
                            .iter()
                            .position(|event| event.id == params.event_id)
                            .ok_or_else(|| {
                                DispatchError::invalid_request("instrument event was not found")
                            })?;
                        events.remove(index);
                    }
                    _ => unreachable!(),
                }
                self.edited(
                    application.update_midi_clip(
                        &clip_id,
                        riffra_core::MidiClipPatch {
                            instrument_control_events: Some(events),
                            ..Default::default()
                        },
                    )?,
                    application,
                )
            }
            CanonicalCommand::SessionApply(params) => {
                self.apply_batch(application, canonical, params)
            }
            CanonicalCommand::SessionSettingsUpdate(patch) => {
                self.edited(application.update_session_settings(patch)?, application)
            }
            CanonicalCommand::Undo(_) => self.edited(application.undo()?, application),
            CanonicalCommand::Redo(_) => self.edited(application.redo()?, application),
            CanonicalCommand::HistoryRestore(params) => {
                self.edited(application.restore(params.revision)?, application)
            }
            CanonicalCommand::MasterGainSet(params) => {
                if !params.gain_db.is_finite() {
                    return Err(DispatchError::invalid_request("master gain must be finite"));
                }
                self.edited(
                    application.update_session_settings(SessionSettingsPatch {
                        master_db: Some(params.gain_db),
                        ..SessionSettingsPatch::default()
                    })?,
                    application,
                )
            }

            CanonicalCommand::TrackAdd(params) => self.created(
                application.add_track_with_created_ids(params.name, params.kind)?,
                application,
            ),
            CanonicalCommand::TrackUpdate(params) => self.edited(
                application.update_track(
                    &params.track_id,
                    TrackPatch {
                        pan_law: params.pan_law,
                        external_audio_source_track_ids: None,
                        name: params.name,
                        gain_db: params.gain_db,
                        pan: params.pan,
                        muted: params.muted,
                        solo: params.solo,
                        armed: params.armed,
                        monitoring: params.monitoring,
                        color: params.color,
                    },
                )?,
                application,
            ),
            CanonicalCommand::TrackRemove(params) => {
                self.edited(application.remove_track(&params.track_id)?, application)
            }
            CanonicalCommand::TrackDuplicate(params) => self.created(
                application.duplicate_track_with_created_ids(&params.track_id)?,
                application,
            ),
            CanonicalCommand::TrackReorder(params) => self.edited(
                application.reorder_track(&params.track_id, params.target_index)?,
                application,
            ),
            CanonicalCommand::TrackAudioInputSet(params) => self.edited(
                application.set_track_audio_input(&params.track_id, Some(params.channel_index))?,
                application,
            ),
            CanonicalCommand::TrackAudioInputClear(params) => self.edited(
                application.set_track_audio_input(&params.track_id, None)?,
                application,
            ),
            CanonicalCommand::TrackMidiInputSet(params) => self.edited(
                application.set_track_midi_input(
                    &params.track_id,
                    MidiInputRoute {
                        device_id: params.device_id,
                        channel: params.channel,
                    },
                )?,
                application,
            ),
            CanonicalCommand::TrackMidiInputClear(params) => self.edited(
                application.set_track_midi_input(&params.track_id, MidiInputRoute::default())?,
                application,
            ),
            CanonicalCommand::MarkerAdd(params) => self.created(
                application.add_marker_with_created_ids(tick(params.position)?, params.name)?,
                application,
            ),
            CanonicalCommand::MarkerUpdate(params) => self.edited(
                application.update_marker(
                    &params.marker_id,
                    MarkerPatch {
                        name: params.name,
                        tick: params.position.map(tick).transpose()?,
                    },
                )?,
                application,
            ),
            CanonicalCommand::MarkerRemove(params) => {
                self.edited(application.remove_marker(&params.marker_id)?, application)
            }
            CanonicalCommand::TimebaseUpdate(params) => self.edited(
                application.update_timebase(self.timebase_update(timebase, params)?)?,
                application,
            ),
            CanonicalCommand::TimebaseSetMap(params) => self.edited(
                application.update_timebase(riffra_core::ProjectTimebase {
                    ppq: timebase.ppq,
                    tempo_changes: params.tempo_changes,
                    time_signature_changes: params.time_signature_changes,
                })?,
                application,
            ),
            CanonicalCommand::LoopRangeSet(params) => self.edited(
                application.update_loop_range(
                    params.enabled,
                    tick(params.start)?,
                    tick(params.end)?,
                )?,
                application,
            ),
            CanonicalCommand::PunchRangeSet(params) => self.edited(
                application.update_punch_range(
                    params.enabled,
                    tick(params.start)?,
                    tick(params.end)?,
                )?,
                application,
            ),
            CanonicalCommand::AutomationSet(params) => self.created(
                application.set_automation_with_created_ids(
                    params.target.clone(),
                    params.interpolation,
                    params
                        .points
                        .into_iter()
                        .map(|point| {
                            let value = match point.value {
                                riffra_api::params::AutomationPointValue::Number(value) => value,
                                riffra_api::params::AutomationPointValue::Display(display) => {
                                    let AutomationTarget::DeviceParameter {
                                        device_id,
                                        parameter_id,
                                    } = &params.target
                                    else {
                                        return Err(DispatchError::invalid_request(
                                            "display values require a device parameter target",
                                        ));
                                    };
                                    let owner = canonical
                                        .session
                                        .arrangement
                                        .device_owner(device_id)
                                        .ok_or_else(|| {
                                            DispatchError::invalid_request(
                                                "unknown automation device",
                                            )
                                        })?;
                                    self.audio
                                        .ok_or_else(DispatchError::requires_live_host)?
                                        .device_parameter_value_for_text(
                                            &owner,
                                            device_id,
                                            parameter_id,
                                            &display,
                                        )
                                        .map_err(DispatchError::CommandFailed)?
                                }
                            };
                            Ok(riffra_core::AutomationPoint {
                                id: point.id,
                                tick: TimelineTick(point.tick),
                                value,
                            })
                        })
                        .collect::<Result<Vec<_>, DispatchError>>()?,
                )?,
                application,
            ),
            CanonicalCommand::AutomationClear(params) => self.created(
                application.set_automation_with_created_ids(
                    params.target,
                    AutomationInterpolation::Linear,
                    Vec::new(),
                )?,
                application,
            ),

            CanonicalCommand::AudioClipAddAsset(params) => self.add_audio_clip(application, params),
            CanonicalCommand::AudioClipUpdate(params) => self.edited(
                application.update_audio_clip(&params.clip_id, params.patch)?,
                application,
            ),
            CanonicalCommand::AudioClipMove(params) => {
                self.edited(application.move_audio_clips(params.moves)?, application)
            }
            CanonicalCommand::AudioClipTrim(params) => {
                let source_frames = self.audio_source_frames(application, &params.clip_id)?;
                self.edited(
                    application.trim_audio_clip(
                        &params.clip_id,
                        TimelineTick(params.start_tick),
                        params.source_range,
                        source_frames,
                    )?,
                    application,
                )
            }
            CanonicalCommand::AudioClipSplit(params) => self.created(
                application.split_audio_clip_with_created_ids(
                    &params.clip_id,
                    TimelineTick(params.split_tick),
                )?,
                application,
            ),
            CanonicalCommand::AudioClipDuplicate(params) => self.created(
                application.duplicate_audio_clip_with_created_ids(&params.clip_id)?,
                application,
            ),
            CanonicalCommand::AudioClipMerge(params) => self.edited(
                application.merge_audio_clips(&params.first_clip_id, &params.second_clip_id)?,
                application,
            ),
            CanonicalCommand::AudioClipCrossfade(params) => self.edited(
                application.crossfade_audio_clips(&params.first_clip_id, &params.second_clip_id)?,
                application,
            ),
            CanonicalCommand::MidiClipCreate(params) => self.created(
                application.create_midi_clip_with_created_ids(
                    &params.track_id,
                    TimelineTick(params.start_tick),
                    params.duration_ticks,
                    params.name,
                )?,
                application,
            ),
            CanonicalCommand::MidiClipAddAsset(params) => self.add_midi_clip(application, params),
            CanonicalCommand::MidiClipUpdate(params) => self.edited(
                application.update_midi_clip(&params.clip_id, params.patch)?,
                application,
            ),
            CanonicalCommand::MidiClipMove(params) => {
                self.edited(application.move_midi_clips(params.moves)?, application)
            }
            CanonicalCommand::MidiClipTrim(params) => self.edited(
                application.trim_midi_clip(
                    &params.clip_id,
                    TimelineTick(params.start_tick),
                    params.duration_ticks,
                )?,
                application,
            ),
            CanonicalCommand::MidiClipMerge(params) => self.edited(
                application.merge_midi_clips(&params.first_clip_id, &params.second_clip_id)?,
                application,
            ),
            CanonicalCommand::MidiClipSplit(params) => self.created(
                application.split_midi_clip_with_created_ids(
                    &params.clip_id,
                    TimelineTick(params.split_tick),
                )?,
                application,
            ),
            CanonicalCommand::MidiClipDuplicate(params) => self.created(
                application.duplicate_midi_clip_with_created_ids(&params.clip_id)?,
                application,
            ),
            CanonicalCommand::MidiNoteAdd(params) => self.created(
                application.insert_midi_notes_with_created_ids(
                    &params.clip_id,
                    vec![riffra_core::application::MidiNoteInput {
                        start_tick: TimelineTick(params.start_tick),
                        pitch: params.pitch,
                        duration_ticks: params.duration_ticks,
                        velocity: params.velocity,
                        channel: params.channel,
                        lyric: params.lyric,
                    }],
                )?,
                application,
            ),
            CanonicalCommand::MidiNoteInsert(params) => self.created(
                application.insert_midi_notes_with_created_ids(&params.clip_id, params.notes)?,
                application,
            ),
            CanonicalCommand::MidiNoteUpdate(params) => self.edited(
                application.update_midi_notes(
                    &params.clip_id,
                    vec![MidiNoteUpdate {
                        note_id: params.note_id,
                        patch: params.patch,
                    }],
                )?,
                application,
            ),
            CanonicalCommand::MidiNoteUpdateMany(params) => self.edited(
                application.update_midi_notes(&params.clip_id, params.updates)?,
                application,
            ),
            CanonicalCommand::MidiNoteRemoveMany(params) => self.edited(
                application.remove_midi_notes(&params.clip_id, params.note_ids)?,
                application,
            ),
            CanonicalCommand::MidiNoteClear(params) => {
                self.edited(application.clear_midi_notes(&params.clip_id)?, application)
            }
            CanonicalCommand::MidiNoteQuantize(params) => self.edited(
                application.quantize_midi_notes(
                    &params.clip_id,
                    params.note_ids,
                    params.grid_ticks,
                )?,
                application,
            ),
            CanonicalCommand::MidiNoteTransform(params) => self.edited(
                application.transform_midi_notes(
                    &params.clip_id,
                    params.note_ids,
                    params.transpose_semitones,
                    params.velocity_offset,
                )?,
                application,
            ),
            CanonicalCommand::MidiNoteDuplicate(params) => self.created(
                application.duplicate_midi_notes_with_created_ids(
                    &params.clip_id,
                    params.note_ids,
                    params.offset_ticks,
                )?,
                application,
            ),
            CanonicalCommand::ClipRemove(params) => self.edited(
                application.remove_timeline_clips(params.audio_clip_ids, params.midi_clip_ids)?,
                application,
            ),
            CanonicalCommand::ClipPaste(params) => self.created(
                application.paste_timeline_clips_with_created_ids(
                    params.audio_clip_ids,
                    params.midi_clip_ids,
                    TimelineTick(params.start_tick),
                )?,
                application,
            ),

            CanonicalCommand::MusicMidiClipCreate(params) => self.created(
                application.create_musical_midi_clip_with_created_ids(
                    &params.track_id,
                    params.start,
                    params.end,
                    params.name,
                )?,
                application,
            ),
            CanonicalCommand::MusicMidiClipResize(params) => {
                if params.start.is_none() && params.end.is_none() {
                    return Err(DispatchError::invalid_request(
                        "MIDI clip resize requires a start or end",
                    ));
                }
                self.edited(
                    application.resize_musical_midi_clip(
                        &params.clip_id,
                        params.start,
                        params.end,
                    )?,
                    application,
                )
            }
            CanonicalCommand::MusicNoteInsert(params) => self.created(
                application.insert_musical_notes_with_created_ids(
                    &params.clip_id,
                    params.clip_to_end,
                    params.notes,
                )?,
                application,
            ),
            CanonicalCommand::MusicNoteUpdate(params) => {
                let patch = MusicalMidiNotePatch {
                    lyric: params.lyric,
                    pitch: params.pitch,
                    position: params.position,
                    duration: params.duration,
                    velocity: params.velocity,
                    channel: params.channel,
                };
                if patch.pitch.is_none()
                    && patch.position.is_none()
                    && patch.duration.is_none()
                    && patch.velocity.is_none()
                    && patch.channel.is_none()
                    && patch.lyric.is_none()
                {
                    return Err(DispatchError::invalid_request(
                        "at least one musical note field is required",
                    ));
                }
                self.edited(
                    application.update_musical_note(&params.clip_id, &params.note_id, patch)?,
                    application,
                )
            }
            CanonicalCommand::MusicNoteRemove(params) => self.edited(
                application.remove_musical_note(&params.clip_id, &params.note_id)?,
                application,
            ),
            CanonicalCommand::MusicNoteTransform(params) => self.created(
                application.transform_musical_notes(MusicalNoteTransformRequest {
                    scope: MusicalNoteScope {
                        clip_id: params.clip_id,
                        track_id: params.track_id,
                    },
                    start: params.start,
                    end: params.end,
                    pitch: params.pitch,
                    channel: params.channel,
                    timing_offset: params.timing_offset,
                    velocity_offset: params.velocity_offset,
                    transpose_semitones: params.transpose_semitones,
                })?,
                application,
            ),
            CanonicalCommand::MusicHarmonyInsert(params) => self.created(
                application.insert_harmony_events_with_created_ids(params.events)?,
                application,
            ),
            CanonicalCommand::MusicHarmonyUpdate(params) => self.edited(
                application.update_harmony_event(
                    &params.event_id,
                    HarmonyEventPatch {
                        start: params.start,
                        end: params.end,
                        chord: params.chord,
                        pitches: params.pitches,
                        root: params.root,
                        bass: params.bass,
                        label: params.label,
                    },
                )?,
                application,
            ),
            CanonicalCommand::MusicHarmonyRemove(params) => self.edited(
                application.remove_harmony_events(params.event_ids)?,
                application,
            ),
            CanonicalCommand::MusicHarmonyRealize(params) => self.created(
                application.realize_harmony_with_created_ids(
                    &params.clip_id,
                    HarmonyRealizeSelection {
                        start: params.start,
                        end: params.end,
                    },
                    ChordVoicingInput {
                        lowest_octave: params.lowest_octave.unwrap_or(3),
                    },
                    params.rhythm,
                    params.velocity,
                    params.channel,
                )?,
                application,
            ),
            CanonicalCommand::MusicPhraseInsert(params) => self.created(
                application.insert_phrase_pattern_with_created_ids(
                    &params.clip_id,
                    params.pattern,
                    params.placements,
                    params.channel,
                )?,
                application,
            ),
            CanonicalCommand::MusicRegionAdd(params) => self.created(
                application.add_region_with_created_ids(params.name, params.start, params.end)?,
                application,
            ),
            CanonicalCommand::MusicRegionUpdate(params) => self.edited(
                application.update_region(
                    &params.region_id,
                    params.name,
                    params.start,
                    params.end,
                )?,
                application,
            ),
            CanonicalCommand::MusicRegionRemove(params) => {
                self.edited(application.remove_region(&params.region_id)?, application)
            }

            CanonicalCommand::InstrumentTrackCreate(params) => {
                self.create_instrument_track(application, canonical, params)
            }
            CanonicalCommand::InstrumentApply(params) => self.apply_instrument(application, params),
            CanonicalCommand::InstrumentMidiSet(params) => self.edited(
                application.set_track_instrument_midi(&params.track_id, params.settings)?,
                application,
            ),
            CanonicalCommand::InstrumentVst3Set(params) => {
                self.set_vst3_instrument(application, params)
            }
            CanonicalCommand::InstrumentClear(params) => self.edited(
                application.set_track_instrument(&params.track_id, None)?,
                application,
            ),
            CanonicalCommand::EffectAdd(params) => self.add_effect(application, params),
            CanonicalCommand::InternalEffectSet(params) => {
                self.set_internal_effect(application, params)
            }
            CanonicalCommand::PluginStateImport(params) => {
                self.import_plugin_state(application, params)
            }
            CanonicalCommand::EffectRemove(params) => self.edited(
                application.remove_effect(&params.owner, &params.device_id)?,
                application,
            ),
            CanonicalCommand::EffectReorder(params) => self.edited(
                application.reorder_effects(&params.owner, params.device_ids)?,
                application,
            ),
            CanonicalCommand::DeviceBypass(params) => self.edited(
                application.set_device_bypassed(
                    &params.owner,
                    &params.device_id,
                    params.bypassed,
                )?,
                application,
            ),
            CanonicalCommand::DeviceParameterSet(_) => Err(DispatchError::requires_live_host()),
            CanonicalCommand::MissingRelink(params) => self.relink_missing(application, params),
            CanonicalCommand::MissingDisablePlugin(params) => self.edited(
                application.disable_missing_plugin(&params.device_id)?,
                application,
            ),
            CanonicalCommand::MissingReplacePlugin(params) => {
                self.replace_missing_plugin(application, params)
            }
            _ => unreachable!("read commands use the read-only canonical executor"),
        }
    }

    /// Reads the song of a revision, from memory for the head and from the
    /// Project's files for any other revision.
    fn revision_session(
        &self,
        canonical: &CanonicalState,
        meta: &RevisionMeta,
    ) -> Result<CreativeSession, DispatchError> {
        if meta.number == canonical.history.head.number {
            return Ok(canonical.session.clone());
        }
        let files = self
            .project_store
            .as_ref()
            .project_files(&canonical.project_id)
            .map_err(|error| DispatchError::CommandFailed(error.to_string()))?;
        files
            .read_revision(meta.number)
            .map_err(|error| DispatchError::CommandFailed(error.to_string()))
    }
}

/// Resolves the two revisions `history.diff` compares, the `to` revision first so
/// that `from: previous` counts back from it.
fn resolve_revisions(
    history: &HistoryIndex,
    params: &HistoryDiffParams,
) -> Result<(RevisionMeta, RevisionMeta), DispatchError> {
    let to = revision_meta(history, &params.to)?;
    let from = match &params.from {
        RevisionRef::Named(NamedRevision::Previous) => previous_meta(history, &to)?,
        reference => revision_meta(history, reference)?,
    };
    Ok((from, to))
}

/// Returns the revision a reference names, other than `previous` relative to `to`.
pub(crate) fn revision_meta(
    history: &HistoryIndex,
    reference: &RevisionRef,
) -> Result<RevisionMeta, DispatchError> {
    match reference {
        RevisionRef::Number(number) => numbered_meta(history, *number),
        RevisionRef::Named(NamedRevision::Head) => Ok(history.head().clone()),
        RevisionRef::Named(NamedRevision::ScoreBase) => history
            .score_base
            .clone()
            .ok_or_else(|| revision_not_found("the Project has no Score base")),
        RevisionRef::Named(NamedRevision::Previous) => {
            Err(invalid_revision_ref("previous is only a from revision"))
        }
    }
}

/// Returns the revision of a number that is on the line or is the score base.
fn numbered_meta(
    history: &HistoryIndex,
    number: RevisionNumber,
) -> Result<RevisionMeta, DispatchError> {
    history
        .entries
        .iter()
        .find(|meta| meta.number == number)
        .or_else(|| {
            history
                .score_base
                .as_ref()
                .filter(|meta| meta.number == number)
        })
        .cloned()
        .ok_or_else(|| revision_not_found(format!("revision {number} was not found")))
}

/// Returns the revision just before `to` on the line.
fn previous_meta(history: &HistoryIndex, to: &RevisionMeta) -> Result<RevisionMeta, DispatchError> {
    history
        .entries
        .iter()
        .position(|meta| meta.number == to.number)
        .and_then(|index| index.checked_sub(1))
        .map(|index| history.entries[index].clone())
        .ok_or_else(|| {
            revision_not_found(format!("revision {} has no previous revision", to.number))
        })
}

fn revision_not_found(message: impl Into<String>) -> DispatchError {
    DispatchError::invalid_request_with_details(
        message,
        serde_json::json!({"kind": "revisionNotFound"}),
    )
}

fn invalid_revision_ref(message: impl Into<String>) -> DispatchError {
    DispatchError::invalid_request_with_details(
        message,
        serde_json::json!({"kind": "invalidRevisionRef"}),
    )
}

fn sidechain_target_to_activate(
    command: &CanonicalCommand,
    canonical: &CanonicalState,
) -> Option<riffra_core::DeviceId> {
    match command {
        CanonicalCommand::SidechainSendAdd(params) => Some(params.target_device_id.clone()),
        CanonicalCommand::SidechainSendUpdate(params) => canonical
            .session
            .arrangement
            .mixer
            .sidechain_sends
            .iter()
            .find(|send| send.id == params.sidechain_send_id)
            .and_then(|send| {
                let target = params
                    .patch
                    .target_device_id
                    .as_ref()
                    .unwrap_or(&send.target_device_id);
                let enabled = params.patch.enabled.unwrap_or(send.enabled);
                (enabled && (!send.enabled || target != &send.target_device_id))
                    .then(|| target.clone())
            }),
        _ => None,
    }
}

fn automation_lane(
    session: &CreativeSession,
    target: AutomationTarget,
) -> Result<Vec<AutomationLane>, DispatchError> {
    if !session.arrangement.has_automation_target(&target) {
        return Err(DispatchError::invalid_request("unknown automation target"));
    }
    Ok(session
        .arrangement
        .automation_lanes
        .iter()
        .filter(|lane| lane.target == target)
        .cloned()
        .collect())
}

fn automation_lanes(
    session: &CreativeSession,
    owner: Option<riffra_core::EffectOwner>,
) -> Result<Vec<AutomationLane>, DispatchError> {
    use riffra_core::EffectOwner;
    let arrangement = &session.arrangement;
    match &owner {
        Some(EffectOwner::Track { id })
            if !arrangement.tracks.iter().any(|track| track.id == *id) =>
        {
            return Err(DispatchError::invalid_request("unknown track"));
        }
        Some(EffectOwner::Bus { id })
            if !arrangement.mixer.buses.iter().any(|bus| bus.id == *id) =>
        {
            return Err(DispatchError::invalid_request("unknown bus"));
        }
        _ => {}
    }
    let mut lanes = arrangement
        .automation_lanes
        .iter()
        .filter(|lane| match (&owner, &lane.target) {
            (None, _) => true,
            (Some(EffectOwner::Track { id }), AutomationTarget::TrackMix { track_id, .. }) => {
                id == track_id
            }
            (Some(EffectOwner::Bus { id }), AutomationTarget::BusMix { bus_id, .. }) => {
                id == bus_id
            }
            (Some(EffectOwner::Master), AutomationTarget::MasterGain) => true,
            (Some(EffectOwner::Track { id }), AutomationTarget::SendLevel { send_id }) => {
                arrangement
                    .mixer
                    .sends
                    .iter()
                    .any(|send| send.id == *send_id && send.track_id == *id)
            }
            (
                Some(EffectOwner::Track { id }),
                AutomationTarget::SidechainSendLevel { sidechain_send_id },
            ) => arrangement
                .mixer
                .sidechain_sends
                .iter()
                .any(|send| send.id == *sidechain_send_id && send.source_track_id == *id),
            (Some(owner), AutomationTarget::DeviceParameter { device_id, .. }) => {
                arrangement.device(owner, device_id).is_ok()
            }
            _ => false,
        })
        .cloned()
        .collect::<Vec<_>>();
    lanes.sort_by(|left, right| left.id.cmp(&right.id));
    Ok(lanes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use riffra_core::{
        AutomationPoint, ChangeKind, ChangeSubject, EffectOwner, Origin, SendPosition,
        SidechainSend, SidechainSendPatch, TimelineTick, Track, TrackMixParameter,
    };

    fn meta(number: RevisionNumber) -> RevisionMeta {
        RevisionMeta {
            number,
            created_at_ms: number,
            origin: Origin::Person,
            action: "edit".into(),
            coalesce: None,
            project_name: None,
        }
    }

    /// A line 1..3 whose head is 2 and whose Score base, 9, is not on it.
    fn history() -> HistoryIndex {
        HistoryIndex {
            entries: vec![meta(1), meta(2), meta(3)],
            cursor: 1,
            score_base: Some(meta(9)),
            next_number: 10,
        }
    }

    fn resolve(
        history: &HistoryIndex,
        from: RevisionRef,
        to: RevisionRef,
    ) -> Result<(RevisionNumber, RevisionNumber), DispatchError> {
        resolve_revisions(history, &HistoryDiffParams { from, to })
            .map(|(from, to)| (from.number, to.number))
    }

    fn rejection_kind(result: Result<(RevisionNumber, RevisionNumber), DispatchError>) -> String {
        match result {
            Err(DispatchError::InvalidRequest {
                details: Some(details),
                ..
            }) => details["kind"].as_str().unwrap().to_owned(),
            other => panic!("expected a rejected revision, got {other:?}"),
        }
    }

    #[test]
    fn revision_refs_resolve_by_number_role_and_previous() {
        // Arrange
        let history = history();

        // Act
        let number = resolve(&history, RevisionRef::Number(1), RevisionRef::Number(3));
        let score_base_number = resolve(
            &history,
            RevisionRef::Number(9),
            RevisionRef::Named(NamedRevision::Head),
        );
        let named = resolve(
            &history,
            RevisionRef::Named(NamedRevision::ScoreBase),
            RevisionRef::Named(NamedRevision::Head),
        );
        let previous = resolve(
            &history,
            RevisionRef::Named(NamedRevision::Previous),
            RevisionRef::Number(3),
        );

        // Assert
        assert_eq!(number.unwrap(), (1, 3));
        assert_eq!(score_base_number.unwrap(), (9, 2));
        assert_eq!(named.unwrap(), (9, 2));
        assert_eq!(previous.unwrap(), (2, 3));
    }

    #[test]
    fn revision_refs_are_rejected_when_they_cannot_resolve() {
        // Arrange
        let history = history();
        let no_score_base = HistoryIndex {
            entries: vec![meta(1)],
            cursor: 0,
            score_base: None,
            next_number: 2,
        };

        // Act
        let unknown_number = resolve(
            &history,
            RevisionRef::Number(4),
            RevisionRef::Named(NamedRevision::Head),
        );
        let missing_score_base = resolve(
            &no_score_base,
            RevisionRef::Number(1),
            RevisionRef::Named(NamedRevision::ScoreBase),
        );
        let previous_to = resolve(
            &history,
            RevisionRef::Number(1),
            RevisionRef::Named(NamedRevision::Previous),
        );
        let previous_of_first = resolve(
            &history,
            RevisionRef::Named(NamedRevision::Previous),
            RevisionRef::Number(1),
        );
        let previous_off_the_line = resolve(
            &history,
            RevisionRef::Named(NamedRevision::Previous),
            RevisionRef::Number(9),
        );

        // Assert
        assert_eq!(rejection_kind(unknown_number), "revisionNotFound");
        assert_eq!(rejection_kind(missing_score_base), "revisionNotFound");
        assert_eq!(rejection_kind(previous_to), "invalidRevisionRef");
        assert_eq!(rejection_kind(previous_of_first), "revisionNotFound");
        assert_eq!(rejection_kind(previous_off_the_line), "revisionNotFound");
    }

    #[test]
    fn history_diff_reads_the_from_revision_from_disk() {
        // Arrange
        let root = std::env::temp_dir().join(format!(
            "riffra-history-diff-{}",
            riffra_core::new_instance_id()
        ));
        let dispatcher = crate::Dispatcher::open(
            root.clone(),
            crate::test_support::prepare_built_in_resource_root(&root),
            root.clone(),
        )
        .unwrap();
        dispatcher
            .dispatch(crate::test_support::command(
                "track.add",
                serde_json::json!({"name": "Bass", "kind": "audio"}),
            ))
            .unwrap();

        // Act
        let result = dispatcher
            .dispatch(crate::test_support::command(
                "history.diff",
                serde_json::json!({"from": 1, "to": "head"}),
            ))
            .unwrap();

        // Assert
        let encoded = serde_json::to_value(&result.output).unwrap();
        assert!(serde_json::from_value::<ControlOutput>(encoded).is_ok());
        let ControlOutput::HistoryDiff(diff) = result.output else {
            panic!("history.diff returns its diff");
        };
        assert_eq!((diff.from.number, diff.to.number), (1, 2));
        assert_eq!(diff.changes.len(), 1);
        let ChangeSubject::Track { track_id, name } = &diff.changes[0].change.subject else {
            panic!("the added track is the only change");
        };
        assert_eq!(diff.changes[0].change.kind, ChangeKind::Added);
        assert_eq!(name, "Bass");
        assert_eq!(diff.groups.len(), 1);
        assert_eq!(diff.groups[0].track_id.as_ref(), Some(track_id));
        assert!(diff.changes[0].position.is_none());
        assert!(diff.changes[0].location.is_none());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn capability_validation_only_runs_when_a_sidechain_route_becomes_active() {
        let mut session = CreativeSession::new(1);
        session.arrangement.tracks.push(Track::audio(
            "track:source".try_into().unwrap(),
            "Source".into(),
        ));
        session
            .arrangement
            .mixer
            .sidechain_sends
            .push(SidechainSend {
                id: "sidechain:1".try_into().unwrap(),
                source_track_id: "track:source".try_into().unwrap(),
                target_device_id: "device:first".try_into().unwrap(),
                level_db: -6.0,
                position: SendPosition::PostFader,
                enabled: false,
            });
        let canonical = crate::test_support::app_core("project:test", session, 0).canonical_state();

        let add = CanonicalCommand::SidechainSendAdd(riffra_api::params::SidechainSendAddParams {
            source_track_id: "track:source".try_into().unwrap(),
            target_device_id: "device:first".try_into().unwrap(),
            level_db: -6.0,
            position: SendPosition::PostFader,
        });
        let activate =
            CanonicalCommand::SidechainSendUpdate(riffra_api::params::SidechainSendUpdateParams {
                sidechain_send_id: "sidechain:1".try_into().unwrap(),
                patch: SidechainSendPatch {
                    enabled: Some(true),
                    ..Default::default()
                },
            });
        let level_change =
            CanonicalCommand::SidechainSendUpdate(riffra_api::params::SidechainSendUpdateParams {
                sidechain_send_id: "sidechain:1".try_into().unwrap(),
                patch: SidechainSendPatch {
                    level_db: Some(-12.0),
                    ..Default::default()
                },
            });
        let retarget =
            CanonicalCommand::SidechainSendUpdate(riffra_api::params::SidechainSendUpdateParams {
                sidechain_send_id: "sidechain:1".try_into().unwrap(),
                patch: SidechainSendPatch {
                    target_device_id: Some("device:second".try_into().unwrap()),
                    enabled: Some(true),
                    ..Default::default()
                },
            });

        assert_eq!(
            sidechain_target_to_activate(&add, &canonical),
            Some("device:first".try_into().unwrap())
        );
        assert_eq!(
            sidechain_target_to_activate(&activate, &canonical),
            Some("device:first".try_into().unwrap())
        );
        assert_eq!(
            sidechain_target_to_activate(&level_change, &canonical),
            None
        );
        assert_eq!(
            sidechain_target_to_activate(&retarget, &canonical),
            Some("device:second".try_into().unwrap())
        );
    }

    #[test]
    fn automation_read_resolves_targets_and_lists_channel_ownership() {
        // Arrange
        let mut session = CreativeSession::new(1);
        session
            .arrangement
            .tracks
            .push(Track::audio("track:1".try_into().unwrap(), "Audio".into()));
        session
            .arrangement
            .mixer
            .sidechain_sends
            .push(SidechainSend {
                id: "sidechain:1".try_into().unwrap(),
                source_track_id: "track:1".try_into().unwrap(),
                target_device_id: "fx:target".try_into().unwrap(),
                level_db: -6.0,
                position: SendPosition::PostFader,
                enabled: true,
            });
        let pan = AutomationTarget::TrackMix {
            track_id: "track:1".try_into().unwrap(),
            parameter: TrackMixParameter::Pan,
        };
        session.arrangement.automation_lanes = vec![
            AutomationLane {
                id: "pan".try_into().unwrap(),
                target: pan.clone(),
                interpolation: AutomationInterpolation::Step,
                points: vec![AutomationPoint {
                    id: "pan-point".into(),
                    tick: TimelineTick(20),
                    value: 0.5,
                }],
            },
            AutomationLane {
                id: "master".try_into().unwrap(),
                target: AutomationTarget::MasterGain,
                interpolation: AutomationInterpolation::Linear,
                points: vec![AutomationPoint {
                    id: "master-point".into(),
                    tick: TimelineTick(0),
                    value: -6.0,
                }],
            },
            AutomationLane {
                id: "sidechain".try_into().unwrap(),
                target: AutomationTarget::SidechainSendLevel {
                    sidechain_send_id: "sidechain:1".try_into().unwrap(),
                },
                interpolation: AutomationInterpolation::Linear,
                points: vec![AutomationPoint {
                    id: "sidechain-point".into(),
                    tick: TimelineTick(0),
                    value: 0.0,
                }],
            },
        ];

        // Act
        let all = automation_lanes(&session, None).unwrap();
        let track = automation_lanes(
            &session,
            Some(EffectOwner::Track {
                id: "track:1".try_into().unwrap(),
            }),
        )
        .unwrap();
        let lane = automation_lane(&session, pan).unwrap();

        // Assert
        assert_eq!(
            all.iter().map(|lane| lane.id.as_str()).collect::<Vec<_>>(),
            ["master", "pan", "sidechain"]
        );
        assert_eq!(lane.len(), 1);
        assert_eq!(lane[0].id.as_str(), "pan");
        assert_eq!(track.len(), 2);
        assert_eq!(track[0].id.as_str(), "pan");
        assert_eq!(track[1].id.as_str(), "sidechain");
        assert!(
            automation_lane(
                &session,
                AutomationTarget::TrackMix {
                    track_id: "missing".try_into().unwrap(),
                    parameter: TrackMixParameter::Volume
                }
            )
            .is_err()
        );
        assert!(
            automation_lanes(
                &session,
                Some(EffectOwner::Bus {
                    id: "missing".into()
                })
            )
            .is_err()
        );
    }
}
