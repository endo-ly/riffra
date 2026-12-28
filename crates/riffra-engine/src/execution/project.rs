use super::*;
use riffra_core::{
    AudioTakeVariant, CreativeSession, FadeShape, InternalInstrumentResource, MidiEventKind,
    MonitoringState, Rig, TrackInstrument, TrackInstrumentSource, TrackKind, TrackWork, Vst3Plugin,
    WorkState,
};
use std::collections::{HashMap, HashSet};

/// Builds a live snapshot from canonical session state and already-resolved resources.
pub(crate) fn project(
    project_id: &str,
    session: &CreativeSession,
    work: &WorkState,
    resources: &ResolvedResources,
) -> Result<ProjectedTimeline, String> {
    let (graph, diagnostics) = project_graph(session, work, resources)?;
    Ok(ProjectedTimeline {
        snapshot: TimelineSnapshot {
            project_id: project_id.to_owned(),
            revision: session.arrangement.revision,
            graph,
        },
        diagnostics,
    })
}

/// Projects canonical arrangement state into the executable execution graph.
///
/// # Errors
///
/// Returns an error when a plugin state cannot be materialized as a file.
pub fn project_graph(
    session: &CreativeSession,
    work: &WorkState,
    resources: &ResolvedResources,
) -> Result<(ExecutionGraph, ProjectionDiagnostics), String> {
    let arrangement = &session.arrangement;
    let mut diagnostics = ProjectionDiagnostics::default();
    for clip in &arrangement.audio_clips {
        if !resources.audio_paths.contains_key(&clip.asset_id) {
            diagnostics.unavailable_clip_ids.push(clip.id.clone());
        }
    }
    let mut audio_clips_by_track: HashMap<&str, Vec<&riffra_core::AudioClip>> = HashMap::new();
    for clip in &arrangement.audio_clips {
        audio_clips_by_track
            .entry(clip.track_id.as_str())
            .or_default()
            .push(clip);
    }
    let mut midi_clips_by_track: HashMap<&str, Vec<&riffra_core::MidiClip>> = HashMap::new();
    for clip in &arrangement.midi_clips {
        midi_clips_by_track
            .entry(clip.track_id.as_str())
            .or_default()
            .push(clip);
    }

    let tracks = arrangement
        .tracks
        .iter()
        .map(|track| -> Result<GraphTrack, String> {
            let track_work = work.track(&track.id);
            let cached_audio = resources.cached_instrument_audio.get(&track.id);
            let instrument = if cached_audio.is_some() {
                None
            } else {
                track
                    .instrument
                    .as_ref()
                    .map(|instrument| project_instrument(instrument, resources, &mut diagnostics))
                    .transpose()?
                    .flatten()
            };

            let effects = project_effects(&track.effects, resources, &mut diagnostics)?;

            let mut audio_clips: Vec<GraphAudioClip> = audio_clips_by_track
                .get(track.id.as_str())
                .into_iter()
                .flatten()
                .filter_map(|clip| {
                    let path = resources.audio_paths.get(&clip.asset_id)?;
                    Some(GraphAudioClip {
                        id: clip.id.clone(),
                        path: path.to_string_lossy().into_owned(),
                        source_sample_rate: clip.source_sample_rate,
                        source_start_frame: clip.source_range.start,
                        source_end_frame: clip.source_range.end,
                        duration_frames: clip.timeline_duration.frames,
                        duration_sample_rate: clip.timeline_duration.sample_rate,
                        start_tick: clip.start_tick.0,
                        fade_in_frames: clip.fade_in.frames,
                        fade_out_frames: clip.fade_out.frames,
                        fade_shape: match clip.fade_shape {
                            FadeShape::Linear => GraphFadeShape::Linear,
                            FadeShape::EqualPower => GraphFadeShape::EqualPower,
                            FadeShape::Smooth => GraphFadeShape::Smooth,
                        },
                        gain_db: clip.gain_db,
                        pan: clip.pan,
                        take_variant: match clip.take_variant {
                            AudioTakeVariant::Raw => GraphTakeVariant::Raw,
                            AudioTakeVariant::Processed => GraphTakeVariant::Processed,
                        },
                        loop_enabled: clip.loop_enabled,
                        muted: clip.muted,
                    })
                })
                .collect();
            if let Some(cached) = cached_audio {
                audio_clips.push(GraphAudioClip {
                    id: riffra_core::ClipId::new(format!("cached-instrument:{}", track.id))
                        .expect("a Track ID is a valid Clip ID suffix"),
                    path: cached.path.to_string_lossy().into_owned(),
                    source_sample_rate: cached.sample_rate,
                    source_start_frame: cached.source_start_frame,
                    source_end_frame: cached.source_end_frame,
                    duration_frames: cached.source_end_frame - cached.source_start_frame,
                    duration_sample_rate: cached.sample_rate,
                    start_tick: cached.start_tick,
                    fade_in_frames: 0,
                    fade_out_frames: 0,
                    fade_shape: GraphFadeShape::Linear,
                    gain_db: 0.0,
                    pan: 0.0,
                    take_variant: GraphTakeVariant::Raw,
                    loop_enabled: false,
                    muted: false,
                });
            }

            // A plugin that sings from its own score would play the notes as an audition sound;
            // the clips still drive the Track, so they reach the engine without notes.
            let sends_notes = !track
                .instrument
                .as_ref()
                .and_then(TrackInstrument::as_vst3)
                .is_some_and(|plugin| resources.own_score_plugin_paths.contains(&plugin.path));
            let midi_clips = if cached_audio.is_some() {
                Vec::new()
            } else {
                midi_clips_by_track
                    .get(track.id.as_str())
                    .into_iter()
                    .flatten()
                    .map(|clip| GraphMidiClip {
                        instrument_control_events: clip.instrument_control_events.clone(),
                        id: clip.id.clone(),
                        start_tick: clip.start_tick.0,
                        duration_ticks: clip.duration_ticks,
                        loop_enabled: clip.loop_enabled,
                        muted: clip.muted,
                        notes: clip
                            .notes
                            .iter()
                            .filter(|_| sends_notes)
                            .map(|note| GraphMidiNote {
                                start_tick: note.start_tick.0,
                                duration_ticks: note.duration_ticks,
                                note: note.note,
                                velocity: note.velocity,
                                channel: note.channel,
                            })
                            .collect(),
                        events: clip
                            .events
                            .iter()
                            .map(|event| GraphMidiEvent {
                                kind: match event.kind {
                                    MidiEventKind::ControlChange => {
                                        GraphMidiEventKind::ControlChange
                                    }
                                    MidiEventKind::PitchBend => GraphMidiEventKind::PitchBend,
                                    MidiEventKind::ChannelPressure => {
                                        GraphMidiEventKind::ChannelPressure
                                    }
                                },
                                tick: event.tick.0,
                                channel: event.channel,
                                data1: event.data1,
                                data2: event.data2,
                            })
                            .collect(),
                    })
                    .collect()
            };

            Ok(GraphTrack {
                pan_law: track.pan_law,
                // An external audio route feeds one instrument. When the
                // instrument is not projected, the route has no consumer and
                // must not reach the engine, whose graph validation requires
                // the pair to stay consistent.
                external_audio_source_track_ids: if instrument.is_some() {
                    track.external_audio_source_track_ids.clone()
                } else {
                    Vec::new()
                },
                output_bus_id: track.output_bus_id.clone(),
                id: track.id.clone(),
                kind: match track.kind {
                    TrackKind::Audio => GraphTrackKind::Audio,
                    TrackKind::Instrument => GraphTrackKind::Instrument,
                },
                gain_db: track.gain_db,
                pan: track.pan,
                muted: track_work.muted,
                solo: track_work.solo,
                armed: track_work.armed,
                monitor_input: monitors_audio_input(track.kind, &track_work),
                audio_input: track_work.audio_input.map(|route| GraphAudioInput {
                    channel_index: route.channel_index,
                }),
                midi_input: GraphMidiInput {
                    device_id: track_work.midi_input.device_id,
                    channel: track_work.midi_input.channel,
                },
                effects,
                instrument,
                audio_clips,
                midi_clips,
            })
        })
        .collect::<Result<Vec<_>, String>>()?;

    let mixer = GraphMixer {
        master_effects: project_effects(
            &arrangement.mixer.master_effects,
            resources,
            &mut diagnostics,
        )?,
        buses: arrangement
            .mixer
            .buses
            .iter()
            .map(|bus| -> Result<GraphMixBus, String> {
                let bus_work = work.bus(&bus.id);
                Ok(GraphMixBus {
                    id: bus.id.clone(),
                    kind: bus.kind,
                    gain_db: bus.gain_db,
                    pan: bus.pan,
                    pan_law: bus.pan_law,
                    muted: bus_work.muted,
                    solo: bus_work.solo,
                    effects: project_effects(&bus.effects, resources, &mut diagnostics)?,
                })
            })
            .collect::<Result<Vec<_>, String>>()?,
        sends: arrangement.mixer.sends.clone(),
        sidechain_sends: arrangement.mixer.sidechain_sends.clone(),
    };
    let mut graph = ExecutionGraph {
        mixer,
        mixdown: GraphMixdown {
            musical_end_tick: riffra_core::entire_arrangement_end_tick(session),
            tail_seconds: work.render.tail_seconds,
            fade_out_seconds: session.settings.mixdown.fade_out_seconds,
            plugin_warm_up_seconds: 0.0,
        },
        timebase: arrangement.timebase.clone(),
        loop_range: GraphLoopRange {
            enabled: work.loop_range.enabled,
            start_tick: work.loop_range.start_tick.0,
            end_tick: work.loop_range.end_tick.0,
        },
        punch_range: work.punch_range.map(|range| GraphTickRange {
            start_tick: range.start_tick.0,
            end_tick: range.end_tick.0,
        }),
        metronome_enabled: work.metronome_enabled,
        metronome_sound: work.metronome_sound,
        master_gain_db: session.settings.master_db,
        automation: arrangement
            .automation_lanes
            .iter()
            .map(|lane| GraphAutomationLane {
                target: lane.target.clone(),
                interpolation: lane.interpolation,
                points: lane
                    .points
                    .iter()
                    .map(|point| GraphAutomationPoint {
                        tick: point.tick.0,
                        value: point.value,
                    })
                    .collect(),
            })
            .collect(),
        tracks,
    };
    let executable_effect_ids: HashSet<_> = graph
        .tracks
        .iter()
        .flat_map(|track| track.effects.iter())
        .chain(graph.mixer.buses.iter().flat_map(|bus| bus.effects.iter()))
        .chain(graph.mixer.master_effects.iter())
        .map(|effect| effect.id())
        .collect();
    let executable_device_ids: HashSet<_> = graph
        .tracks
        .iter()
        .filter_map(|track| track.instrument.as_ref())
        .map(|instrument| match instrument {
            GraphInstrument::Vst3 { id, .. } | GraphInstrument::Internal { id, .. } => id.as_str(),
        })
        .chain(executable_effect_ids.iter().copied())
        .collect();
    graph
        .mixer
        .sidechain_sends
        .retain(|send| executable_effect_ids.contains(send.target_device_id.as_str()));
    let executable_sidechain_ids: HashSet<_> = graph
        .mixer
        .sidechain_sends
        .iter()
        .map(|send| send.id.as_str())
        .collect();
    graph.automation.retain(|lane| match &lane.target {
        riffra_core::AutomationTarget::SidechainSendLevel { sidechain_send_id } => {
            executable_sidechain_ids.contains(sidechain_send_id.as_str())
        }
        riffra_core::AutomationTarget::DeviceParameter { device_id, .. } => {
            executable_device_ids.contains(device_id.as_str())
        }
        _ => true,
    });

    Ok((graph, diagnostics))
}

/// Projects one assigned instrument. A bypassed instrument holds no runtime,
/// so it never reaches the engine.
fn project_instrument(
    instrument: &TrackInstrument,
    resources: &ResolvedResources,
    diagnostics: &mut ProjectionDiagnostics,
) -> Result<Option<GraphInstrument>, String> {
    if instrument.bypassed {
        return Ok(None);
    }
    let source = &instrument.source;
    match source {
        TrackInstrumentSource::Vst3(plugin) => {
            Ok(
                plugin_state(&instrument.id, plugin, false, resources, diagnostics)?.map(|state| {
                    GraphInstrument::Vst3 {
                        id: instrument.id.clone(),
                        path: plugin.path.clone(),
                        plugin_identifier: plugin.plugin_identifier.clone(),
                        state,
                        midi: instrument.midi.clone(),
                        plays_own_score: resources.own_score_plugin_paths.contains(&plugin.path),
                    }
                }),
            )
        }
        TrackInstrumentSource::Internal {
            definition_json,
            resource: InternalInstrumentResource::BuiltInPreset { preset_id },
        } => Ok(resources
            .built_in_base_dirs
            .get(preset_id)
            .map(|base_dir| GraphInstrument::Internal {
                id: instrument.id.clone(),
                definition_json: definition_json.clone(),
                definition_base_dir: base_dir.to_string_lossy().into_owned(),
                midi: instrument.midi.clone(),
            })
            .or_else(|| {
                diagnostics.missing_device_ids.push(instrument.id.clone());
                None
            })),
        TrackInstrumentSource::Internal {
            definition_json,
            resource: InternalInstrumentResource::UserSnapshot { snapshot_id, .. },
        } => Ok(Some(GraphInstrument::Internal {
            id: instrument.id.clone(),
            definition_json: definition_json.clone(),
            definition_base_dir: resources
                .data_root
                .join("project-instruments")
                .join(snapshot_id)
                .to_string_lossy()
                .into_owned(),
            midi: instrument.midi.clone(),
        })),
    }
}

/// Projects the effect chain of one channel in execution order.
///
/// Bypassed devices stay in the graph and carry their canonical bypass flag so
/// the native chain applies bypass without replacing prepared plugin
/// instances.
pub(super) fn project_effects(
    effects: &[riffra_core::EffectDevice],
    resources: &ResolvedResources,
    diagnostics: &mut ProjectionDiagnostics,
) -> Result<Vec<GraphEffectDevice>, String> {
    let mut projected = Vec::new();
    for device in effects {
        match &device.source {
            riffra_core::EffectDeviceSource::Internal(internal) => {
                projected.push(GraphEffectDevice::Internal {
                    id: device.id.clone(),
                    effect_type: internal.effect_type,
                    bypassed: device.bypassed,
                    parameter_values: internal.projection_values(),
                });
            }
            riffra_core::EffectDeviceSource::Vst3(plugin) => {
                let Some(state) =
                    plugin_state(&device.id, plugin, device.bypassed, resources, diagnostics)?
                else {
                    continue;
                };
                projected.push(GraphEffectDevice::Vst3 {
                    id: device.id.clone(),
                    path: plugin.path.clone(),
                    plugin_identifier: plugin.plugin_identifier.clone(),
                    state,
                });
            }
        }
    }
    Ok(projected)
}

/// Decides whether a Track monitors its physical audio input: an Audio Track
/// set to `On`, or set to `Auto` while armed.
fn monitors_audio_input(kind: TrackKind, work: &TrackWork) -> bool {
    kind == TrackKind::Audio
        && match work.monitoring {
            MonitoringState::On => true,
            MonitoringState::Auto => work.armed,
            MonitoringState::Off => false,
        }
}

/// Projects one device that holds an audio instance. A plugin that is not
/// installed is recorded as a missing device; a disabled placeholder is
/// skipped.
fn plugin_state(
    device_id: &riffra_core::DeviceId,
    plugin: &Vst3Plugin,
    bypassed: bool,
    resources: &ResolvedResources,
    diagnostics: &mut ProjectionDiagnostics,
) -> Result<Option<GraphPluginState>, String> {
    if plugin.disabled_placeholder {
        return Ok(None);
    }
    if resources
        .quarantined_plugin_paths
        .iter()
        .any(|path| riffra_catalog::plugins::catalog::same_plugin_path(path, &plugin.path))
    {
        diagnostics.quarantined_device_ids.push(device_id.clone());
        tracing::warn!(
            device_id = %device_id,
            plugin_path = %plugin.path,
            "a plugin that crashed the audio engine is bypassed for this Runtime session"
        );
        return Ok(None);
    }
    if !resources.existing_plugin_paths.contains(&plugin.path) {
        diagnostics.missing_device_ids.push(device_id.clone());
        return Ok(None);
    }
    let state_file_path = match plugin.state_data.as_ref().filter(|state| !state.is_empty()) {
        Some(state) => Some(
            riffra_host::runtime_state::materialize_plugin_state(&resources.data_root, state)
                .map_err(|error| {
                    format!(
                        "plugin state for device {device_id} could not be materialized: {error}"
                    )
                })?
                .to_string_lossy()
                .into_owned(),
        ),
        None => None,
    };
    Ok(Some(GraphPluginState {
        state_file_path,
        parameter_values: plugin.parameter_values.clone(),
        program_index: plugin.program_index,
        bypassed,
        acknowledged_edit_token: None,
    }))
}

/// Projects one rig for the realtime sidecar.
///
/// The prepared rig chain survives projections, so its projection carries
/// bypassed effects and the native side applies the bypass. Unavailable
/// effects are removed by the same rule the arrangement graph applies.
pub fn project_rig(
    rig: &Rig,
    revision: u64,
    data_root: &std::path::Path,
) -> Result<RigProjection, String> {
    let resources = super::resolve::resolve_effects(data_root, &rig.effects);
    let mut diagnostics = ProjectionDiagnostics::default();
    let effects: Vec<GraphEffectDevice> =
        project_effects(&rig.effects, &resources, &mut diagnostics)?;
    if !diagnostics.missing_device_ids.is_empty() {
        tracing::warn!(
            rig_id = %rig.id,
            missing_device_ids = ?diagnostics.missing_device_ids,
            "rig projection omitted unavailable devices"
        );
    }
    Ok(RigProjection {
        rig_id: rig.id.clone(),
        revision,
        audio_input_channel: rig.audio_input.channel_index,
        gain_db: rig.gain_db,
        effects,
    })
}

#[cfg(test)]
mod rig_tests {
    use super::*;
    use riffra_core::EffectDevice;

    fn plugin_device(id: &str, path: &str, bypassed: bool) -> EffectDevice {
        let mut device =
            EffectDevice::new(id.try_into().unwrap(), "Effect".into(), path.into()).unwrap();
        device.bypassed = bypassed;
        device
    }

    #[test]
    fn projection_carries_available_effects_with_their_bypass_and_the_channel_gain() {
        // Arrange
        let root = std::env::temp_dir().join(format!(
            "riffra-rig-projection-{}",
            riffra_core::new_instance_id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let existing = root.join("effect.vst3");
        std::fs::write(&existing, b"plugin").unwrap();
        let mut rig = Rig::create("Live".into(), 2).unwrap();
        rig.gain_db = -3.0;
        rig.effects = vec![
            plugin_device("device:kept", &existing.to_string_lossy(), false),
            plugin_device("device:bypassed", &existing.to_string_lossy(), true),
            plugin_device(
                "device:missing",
                &root.join("missing.vst3").to_string_lossy(),
                false,
            ),
        ];

        // Act
        let projection = project_rig(&rig, 7, &root).unwrap();

        // Assert
        assert_eq!(projection.rig_id, rig.id);
        assert_eq!(projection.revision, 7);
        assert_eq!(projection.audio_input_channel, 2);
        assert_eq!(projection.gain_db, -3.0);
        assert_eq!(
            projection
                .effects
                .iter()
                .map(|device| match device {
                    GraphEffectDevice::Vst3 { id, state, .. } => (id.as_str(), state.bypassed),
                    GraphEffectDevice::Internal { id, bypassed, .. } => (id.as_str(), *bypassed),
                })
                .collect::<Vec<_>>(),
            [("device:kept", false), ("device:bypassed", true)]
        );
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use riffra_core::{
        AudioClip, AudioInputRoute, AutomationLane, AutomationPoint, AutomationTarget,
        EffectDevice, MidiClip, MidiEvent, MidiInputRoute, MidiNote, Track, TrackInstrument,
        TrackMixParameter, WorkState,
    };
    use std::collections::{HashMap, HashSet};
    use std::path::PathBuf;

    fn plugin_device(id: &str, name: &str, path: &str, disabled: bool) -> EffectDevice {
        let mut device =
            EffectDevice::new(id.try_into().unwrap(), name.into(), path.into()).unwrap();
        device.as_vst3_mut().unwrap().disabled_placeholder = disabled;
        device
    }

    #[test]
    fn bypassed_effects_stay_in_the_graph_with_their_bypass_flag() {
        // Arrange
        let mut native = EffectDevice::internal(
            "device:native".try_into().unwrap(),
            "Compressor".into(),
            riffra_core::InternalEffect::new(riffra_core::InternalEffectType::Compressor(
                riffra_core::CompressorMode::Clean,
            )),
        )
        .unwrap();
        native.bypassed = true;
        let mut bypassed_vst3 = plugin_device("device:vst3", "FX", "fx.vst3", false);
        bypassed_vst3.bypassed = true;
        let effects = vec![bypassed_vst3, native];
        let mut diagnostics = ProjectionDiagnostics::default();
        // A crash breadcrumb names a native effect by its catalog identity; the
        // device still belongs to the graph.
        let mut resources = resources();
        resources.quarantined_plugin_paths = vec!["internal:compressor:clean".into()];

        // Act
        let projected = project_effects(&effects, &resources, &mut diagnostics).unwrap();

        // Assert
        assert_eq!(projected.len(), 2);
        match &projected[0] {
            GraphEffectDevice::Vst3 { id, state, .. } => {
                assert_eq!(id.as_str(), "device:vst3");
                assert!(state.bypassed);
            }
            device => panic!("unexpected device: {device:?}"),
        }
        match &projected[1] {
            GraphEffectDevice::Internal {
                id,
                effect_type,
                bypassed,
                parameter_values,
            } => {
                assert_eq!(id.as_str(), "device:native");
                assert_eq!(
                    *effect_type,
                    riffra_core::InternalEffectType::Compressor(riffra_core::CompressorMode::Clean)
                );
                assert!(*bypassed);
                assert_eq!(parameter_values.len(), 12);
            }
            device => panic!("unexpected device: {device:?}"),
        }
    }

    fn resources() -> ResolvedResources {
        ResolvedResources::for_projection(
            PathBuf::from("data-root"),
            HashMap::new(),
            HashSet::from(["fx.vst3".to_owned(), "instrument.vst3".to_owned()]),
            HashMap::from([("preset".to_owned(), PathBuf::from("builtins/preset"))]),
        )
    }

    #[test]
    fn projects_execution_fields_and_ignores_presentation_metadata() {
        let mut session = CreativeSession::new(1);
        session.arrangement.revision = 23;
        session.arrangement.timebase = riffra_core::ProjectTimebase {
            ppq: 960,
            tempo_changes: vec![riffra_core::TempoChange {
                tick: 0,
                bpm: 123.5,
            }],
            time_signature_changes: vec![riffra_core::TimeSignatureChange {
                tick: 0,
                numerator: 7,
                denominator: 8,
            }],
        };
        let mut work = WorkState::for_song(&session);
        work.loop_range = riffra_core::TimelineLoopRange {
            enabled: true,
            start_tick: riffra_core::TimelineTick(120),
            end_tick: riffra_core::TimelineTick(3_840),
        };
        work.punch_range = Some(riffra_core::TimelinePunchRange {
            start_tick: riffra_core::TimelineTick(240),
            end_tick: riffra_core::TimelineTick(1_920),
        });
        session.settings.master_db = -6.0;
        work.metronome_enabled = true;
        work.metronome_sound = riffra_core::MetronomeSound::Wood;

        let mut audio = Track::audio("track:audio".try_into().unwrap(), "Audio".into());
        audio.gain_db = -3.0;
        audio.pan = 0.25;
        *work.track_mut(&"track:audio".try_into().unwrap()) = TrackWork {
            muted: true,
            solo: true,
            armed: true,
            monitoring: MonitoringState::Auto,
            audio_input: Some(AudioInputRoute { channel_index: 3 }),
            ..TrackWork::default()
        };
        audio
            .effects
            .push(plugin_device("device:fx", "FX", "fx.vst3", false));
        let mut instrument =
            Track::instrument("track:instrument".try_into().unwrap(), "Keys".into());
        *work.track_mut(&"track:instrument".try_into().unwrap()) = TrackWork {
            muted: true,
            armed: true,
            monitoring: MonitoringState::On,
            midi_input: MidiInputRoute {
                device_id: Some("midi:1".into()),
                channel: Some(2),
            },
            ..TrackWork::default()
        };
        instrument.gain_db = -4.0;
        instrument.pan = -0.5;
        instrument.instrument = Some(
            TrackInstrument::vst3(
                "instrument:vst3".try_into().unwrap(),
                "VST".into(),
                "instrument.vst3".into(),
            )
            .unwrap(),
        );
        let mut built_in =
            Track::instrument("track:internal".try_into().unwrap(), "Internal".into());
        built_in.instrument = Some(
            TrackInstrument::built_in(
                "instrument:internal".try_into().unwrap(),
                "Internal".into(),
                "preset".into(),
                "{\"schemaVersion\":1}".into(),
            )
            .unwrap(),
        );
        session.arrangement.tracks = vec![audio, instrument, built_in];
        session.arrangement.tracks[0].output_bus_id = Some("bus:group".into());
        for (id, kind) in [
            ("bus:group", riffra_core::MixBusKind::Group),
            ("bus:return", riffra_core::MixBusKind::Return),
        ] {
            session.arrangement.mixer.buses.push(riffra_core::MixBus {
                id: id.into(),
                name: id.into(),
                kind,
                gain_db: -2.0,
                pan: 0.2,
                pan_law: riffra_core::PanLaw::UnityCenterStereo,
                effects: vec![plugin_device(&format!("{id}:fx"), "FX", "fx.vst3", false)],
            });
        }
        session.arrangement.mixer.master_effects.push(plugin_device(
            "device:master",
            "FX",
            "fx.vst3",
            false,
        ));
        session.arrangement.mixer.sends.push(riffra_core::Send {
            id: "send:audio".try_into().unwrap(),
            track_id: "track:audio".try_into().unwrap(),
            return_bus_id: "bus:return".into(),
            level_db: -8.0,
            position: riffra_core::SendPosition::PostFader,
            enabled: true,
        });
        session
            .arrangement
            .mixer
            .sidechain_sends
            .push(riffra_core::SidechainSend {
                id: "sidechain:audio".try_into().unwrap(),
                source_track_id: "track:audio".try_into().unwrap(),
                target_device_id: "bus:return:fx".try_into().unwrap(),
                level_db: -12.0,
                position: riffra_core::SendPosition::PreFader,
                enabled: false,
            });

        let audio_asset_id = riffra_core::mint_asset_id();
        let mut audio_clip = AudioClip::full_source(
            "clip:audio".try_into().unwrap(),
            "Audio clip".into(),
            "track:audio".try_into().unwrap(),
            audio_asset_id.clone(),
            riffra_core::TimelineTick(480),
            48_000,
            96_000,
        );
        audio_clip.source_range = riffra_core::FrameRange {
            start: 12,
            end: 96_000,
        };
        audio_clip.timeline_duration = riffra_core::FrameDuration {
            frames: 48_000,
            sample_rate: 44_100,
        };
        audio_clip.fade_in = riffra_core::FrameDuration {
            frames: 128,
            sample_rate: 48_000,
        };
        audio_clip.fade_out = riffra_core::FrameDuration {
            frames: 256,
            sample_rate: 48_000,
        };
        audio_clip.fade_shape = FadeShape::Smooth;
        audio_clip.gain_db = -2.0;
        audio_clip.pan = 0.5;
        audio_clip.take_variant = AudioTakeVariant::Processed;
        audio_clip.loop_enabled = true;
        audio_clip.muted = true;
        session.arrangement.audio_clips.push(audio_clip);
        let mut midi = MidiClip {
            instrument_control_events: Vec::new(),
            id: "clip:midi".try_into().unwrap(),
            name: "MIDI".into(),
            track_id: "track:instrument".try_into().unwrap(),
            asset_id: None,
            start_tick: riffra_core::TimelineTick(120),
            duration_ticks: 960,
            notes: vec![MidiNote {
                lyric: None,
                id: "note:ignored".into(),
                note: 60,
                start_tick: riffra_core::TimelineTick(0),
                duration_ticks: 480,
                velocity: 100,
                channel: 1,
            }],
            events: vec![
                MidiEvent {
                    id: "event:ignored".into(),
                    kind: MidiEventKind::ControlChange,
                    tick: riffra_core::TimelineTick(480),
                    channel: 1,
                    data1: 7,
                    data2: 64,
                },
                MidiEvent {
                    id: "event:pitch".into(),
                    kind: MidiEventKind::PitchBend,
                    tick: riffra_core::TimelineTick(600),
                    channel: 2,
                    data1: 1,
                    data2: 2,
                },
                MidiEvent {
                    id: "event:pressure".into(),
                    kind: MidiEventKind::ChannelPressure,
                    tick: riffra_core::TimelineTick(720),
                    channel: 3,
                    data1: 4,
                    data2: 5,
                },
            ],
            muted: false,
            loop_enabled: false,
            recording_take_id: None,
        };
        session.arrangement.midi_clips.push(midi.clone());
        session.arrangement.automation_lanes = vec![
            AutomationLane {
                id: "lane:volume".try_into().unwrap(),
                target: AutomationTarget::TrackMix {
                    track_id: "track:audio".try_into().unwrap(),
                    parameter: TrackMixParameter::Volume,
                },
                interpolation: riffra_core::AutomationInterpolation::Linear,
                points: vec![AutomationPoint {
                    id: "point:ignored".into(),
                    tick: riffra_core::TimelineTick(240),
                    value: -3.0,
                }],
            },
            AutomationLane {
                id: "lane:pan".try_into().unwrap(),
                target: AutomationTarget::TrackMix {
                    track_id: "track:audio".try_into().unwrap(),
                    parameter: TrackMixParameter::Pan,
                },
                interpolation: riffra_core::AutomationInterpolation::Linear,
                points: vec![AutomationPoint {
                    id: "point:pan".into(),
                    tick: riffra_core::TimelineTick(360),
                    value: 0.75,
                }],
            },
        ];

        let targets = [
            AutomationTarget::BusMix {
                bus_id: "bus:group".into(),
                parameter: riffra_core::BusMixParameter::Gain,
            },
            AutomationTarget::BusMix {
                bus_id: "bus:return".into(),
                parameter: riffra_core::BusMixParameter::Pan,
            },
            AutomationTarget::MasterGain,
            AutomationTarget::SendLevel {
                send_id: "send:audio".try_into().unwrap(),
            },
            AutomationTarget::SidechainSendLevel {
                sidechain_send_id: "sidechain:audio".try_into().unwrap(),
            },
            AutomationTarget::DeviceParameter {
                device_id: "device:master".try_into().unwrap(),
                parameter_id: "stable-gain".into(),
            },
        ];
        for (index, target) in targets.iter().enumerate() {
            session.arrangement.automation_lanes.push(AutomationLane {
                id: format!("lane:{index}").try_into().unwrap(),
                target: target.clone(),
                interpolation: riffra_core::AutomationInterpolation::Step,
                points: vec![AutomationPoint {
                    id: format!("point:{index}"),
                    tick: riffra_core::TimelineTick(240),
                    value: 0.0,
                }],
            });
        }

        let projection_resources = ResolvedResources::for_projection(
            PathBuf::from("data-root"),
            HashMap::from([(audio_asset_id, PathBuf::from("audio/clip.wav"))]),
            HashSet::from(["fx.vst3".to_owned(), "instrument.vst3".to_owned()]),
            HashMap::from([("preset".to_owned(), PathBuf::from("builtins/preset"))]),
        );
        let first = project_graph(&session, &work, &projection_resources).unwrap();
        session.arrangement.tracks[0].name = "Renamed".into();
        work.track_mut(&"track:audio".try_into().unwrap()).color = Some("#123456".into());
        midi.name = "Renamed MIDI".into();
        midi.notes[0].id = "note:changed".into();
        session.arrangement.midi_clips[0] = midi;
        let second = project_graph(&session, &work, &projection_resources).unwrap();

        assert_eq!(first, second);
        let (graph, diagnostics) = first;
        assert_eq!(diagnostics, ProjectionDiagnostics::default());
        assert_eq!(graph.timebase.tempo_changes[0].bpm, 123.5);
        assert_eq!(graph.loop_range.start_tick, 120);
        assert_eq!(graph.loop_range.end_tick, 3_840);
        assert_eq!(
            graph.punch_range,
            Some(GraphTickRange {
                start_tick: 240,
                end_tick: 1_920,
            })
        );
        assert!(graph.metronome_enabled);
        assert_eq!(graph.metronome_sound, riffra_core::MetronomeSound::Wood);
        assert_eq!(graph.master_gain_db, -6.0);
        assert_eq!(graph.tracks[0].output_bus_id.as_deref(), Some("bus:group"));
        assert_eq!(graph.mixer.buses.len(), 2);
        assert_eq!(graph.mixer.buses[1].effects[0].id(), "bus:return:fx");
        assert_eq!(graph.mixer.master_effects[0].id(), "device:master");
        assert_eq!(graph.mixer.sends, session.arrangement.mixer.sends);
        assert_eq!(
            graph.mixer.sidechain_sends,
            session.arrangement.mixer.sidechain_sends
        );
        assert_eq!(graph.tracks.len(), 3);
        assert_eq!(graph.tracks[0].kind, GraphTrackKind::Audio);
        assert_eq!(graph.tracks[0].gain_db, -3.0);
        assert_eq!(graph.tracks[0].pan, 0.25);
        assert!(graph.tracks[0].muted && graph.tracks[0].solo && graph.tracks[0].armed);
        assert!(graph.tracks[0].monitor_input);
        assert_eq!(graph.tracks[0].effects.len(), 1);
        assert_eq!(graph.tracks[0].audio_clips.len(), 1);
        assert_eq!(graph.tracks[0].audio_clips[0].path, "audio/clip.wav");
        assert_eq!(graph.tracks[0].audio_clips[0].source_start_frame, 12);
        assert_eq!(graph.tracks[0].audio_clips[0].duration_sample_rate, 44_100);
        assert_eq!(
            graph.tracks[0].audio_clips[0].fade_shape,
            GraphFadeShape::Smooth
        );
        assert_eq!(
            graph.tracks[0].audio_clips[0].take_variant,
            GraphTakeVariant::Processed
        );
        assert!(graph.tracks[0].audio_clips[0].loop_enabled);
        assert!(graph.tracks[0].audio_clips[0].muted);
        assert_eq!(
            graph.tracks[0].audio_input.as_ref().unwrap().channel_index,
            3
        );
        assert_eq!(graph.automation[0].points[0].value, -3.0);
        assert_eq!(graph.automation[1].points[0].value, 0.75);
        assert_eq!(graph.automation.len(), 8);
        for (lane, target) in graph.automation[2..].iter().zip(targets) {
            assert_eq!(lane.target, target);
            assert_eq!(
                lane.interpolation,
                riffra_core::AutomationInterpolation::Step
            );
            assert_eq!(
                lane.points,
                vec![GraphAutomationPoint {
                    tick: 240,
                    value: 0.0
                }]
            );
        }
        assert_eq!(
            graph.tracks[1].midi_input.device_id.as_deref(),
            Some("midi:1")
        );
        assert_eq!(graph.tracks[1].midi_input.channel, Some(2));
        assert_eq!(graph.tracks[1].midi_clips[0].notes[0].note, 60);
        assert_eq!(graph.tracks[1].midi_clips[0].events[0].data2, 64);
        assert_eq!(
            graph.tracks[1].midi_clips[0].events[1].kind,
            GraphMidiEventKind::PitchBend
        );
        assert_eq!(
            graph.tracks[1].midi_clips[0].events[2].kind,
            GraphMidiEventKind::ChannelPressure
        );
        assert!(matches!(
            graph.tracks[1].instrument,
            Some(GraphInstrument::Vst3 {
                plays_own_score: false,
                ..
            })
        ));
        assert!(matches!(
            graph.tracks[2].instrument,
            Some(GraphInstrument::Internal { .. })
        ));

        let mut own_score_resources = projection_resources;
        own_score_resources.own_score_plugin_paths = HashSet::from(["instrument.vst3".to_owned()]);
        let (own_score, _) = project_graph(&session, &work, &own_score_resources).unwrap();
        assert!(matches!(
            own_score.tracks[1].instrument,
            Some(GraphInstrument::Vst3 {
                plays_own_score: true,
                ..
            })
        ));
        let clip = &own_score.tracks[1].midi_clips[0];
        assert!(clip.notes.is_empty());
        assert_eq!(clip.events.len(), 3);
        assert_eq!(clip.duration_ticks, 960);
    }

    #[test]
    fn projects_plugin_state_as_a_raw_binary_file_reference() {
        // Arrange
        let root = std::env::temp_dir().join(format!(
            "riffra-plugin-state-projection-{}",
            riffra_core::new_instance_id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let plugin_path = root.join("fx.vst3");
        std::fs::write(&plugin_path, b"plugin").unwrap();
        let mut session = CreativeSession::new(1);
        let mut track = Track::audio("track:audio".try_into().unwrap(), "Audio".into());
        let mut device = plugin_device("device:fx", "FX", &plugin_path.to_string_lossy(), false);
        device.as_vst3_mut().unwrap().state_data = Some("c3RhdGU=".into());
        device.as_vst3_mut().unwrap().program_index = Some(2);
        track.effects.push(device);
        session.arrangement.tracks.push(track);
        let resources = ResolvedResources::for_projection(
            root.clone(),
            HashMap::new(),
            HashSet::from([plugin_path.to_string_lossy().into_owned()]),
            HashMap::new(),
        );

        // Act
        let (graph, diagnostics) =
            project_graph(&session, &WorkState::for_song(&session), &resources).unwrap();
        let (repeated, _) =
            project_graph(&session, &WorkState::for_song(&session), &resources).unwrap();

        // Assert
        let GraphEffectDevice::Vst3 { state, .. } = &graph.tracks[0].effects[0] else {
            panic!("expected a VST3 effect");
        };
        let state_file_path = state.state_file_path.as_deref().unwrap();
        assert!(
            state_file_path.starts_with(
                &root
                    .join("runtime-state")
                    .join("blobs")
                    .to_string_lossy()
                    .into_owned()
            )
        );
        assert_eq!(state.program_index, Some(2));
        assert_eq!(state.acknowledged_edit_token, None);
        assert_eq!(std::fs::read(state_file_path).unwrap(), b"state");
        let GraphEffectDevice::Vst3 {
            state: repeated_state,
            ..
        } = &repeated.tracks[0].effects[0]
        else {
            panic!("expected a VST3 effect");
        };
        assert_eq!(
            repeated_state.state_file_path.as_deref(),
            Some(state_file_path)
        );
        let json = serde_json::to_value(state).unwrap();
        assert!(json.get("stateData").is_none());
        assert_eq!(json["stateFilePath"], state_file_path);
        assert_eq!(diagnostics, ProjectionDiagnostics::default());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn projects_cached_instrument_audio_as_pre_effects_clip() {
        // Arrange
        let mut session = CreativeSession::new(1);
        let mut track = Track::instrument("track:keys".try_into().unwrap(), "Keys".into());
        track.gain_db = -2.0;
        track.pan = 0.5;
        track.output_bus_id = Some("bus:group".into());
        track.instrument = Some(
            TrackInstrument::vst3(
                "instrument:vst3".try_into().unwrap(),
                "Keys".into(),
                "instrument.vst3".into(),
            )
            .unwrap(),
        );
        track
            .effects
            .push(plugin_device("device:fx", "FX", "fx.vst3", false));
        session.arrangement.tracks.push(track);
        session.arrangement.midi_clips.push(MidiClip {
            instrument_control_events: Vec::new(),
            id: "clip:midi".try_into().unwrap(),
            name: "MIDI".into(),
            track_id: "track:keys".try_into().unwrap(),
            asset_id: None,
            start_tick: riffra_core::TimelineTick(0),
            duration_ticks: 960,
            notes: Vec::new(),
            events: Vec::new(),
            muted: false,
            loop_enabled: false,
            recording_take_id: None,
        });
        let audio_asset_id = riffra_core::mint_asset_id();
        session.arrangement.audio_clips.push(AudioClip::full_source(
            "clip:existing".try_into().unwrap(),
            "Existing".into(),
            "track:keys".try_into().unwrap(),
            audio_asset_id.clone(),
            riffra_core::TimelineTick(0),
            48_000,
            48_000,
        ));
        session.arrangement.automation_lanes = vec![
            AutomationLane {
                id: "lane:instrument".try_into().unwrap(),
                target: AutomationTarget::DeviceParameter {
                    device_id: "instrument:vst3".try_into().unwrap(),
                    parameter_id: "Gain".into(),
                },
                interpolation: riffra_core::AutomationInterpolation::Linear,
                points: vec![AutomationPoint {
                    id: "point:instrument".into(),
                    tick: riffra_core::TimelineTick(0),
                    value: 0.5,
                }],
            },
            AutomationLane {
                id: "lane:effect".try_into().unwrap(),
                target: AutomationTarget::DeviceParameter {
                    device_id: "device:fx".try_into().unwrap(),
                    parameter_id: "Threshold".into(),
                },
                interpolation: riffra_core::AutomationInterpolation::Linear,
                points: vec![AutomationPoint {
                    id: "point:effect".into(),
                    tick: riffra_core::TimelineTick(0),
                    value: 0.5,
                }],
            },
        ];
        let mut resources = resources();
        resources
            .audio_paths
            .insert(audio_asset_id, PathBuf::from("existing.wav"));
        resources.insert_cached_instrument_audio(
            "track:keys".try_into().unwrap(),
            CachedInstrumentAudio {
                path: PathBuf::from("cache/keys.wav"),
                sample_rate: 48_000,
                start_tick: 960,
                source_start_frame: 4_800,
                source_end_frame: 96_000,
            },
        );

        // Act
        let (graph, diagnostics) =
            project_graph(&session, &WorkState::for_song(&session), &resources).unwrap();

        // Assert
        assert_eq!(diagnostics, ProjectionDiagnostics::default());
        let projected = &graph.tracks[0];
        assert!(projected.instrument.is_none());
        assert!(projected.midi_clips.is_empty());
        assert_eq!(projected.gain_db, -2.0);
        assert_eq!(projected.pan, 0.5);
        assert_eq!(projected.output_bus_id.as_deref(), Some("bus:group"));
        assert_eq!(projected.effects.len(), 1);
        assert_eq!(projected.audio_clips.len(), 2);
        assert_eq!(projected.audio_clips[0].path, "existing.wav");
        let cached = &projected.audio_clips[1];
        assert_eq!(cached.path, "cache/keys.wav");
        assert_eq!(cached.source_sample_rate, 48_000);
        assert_eq!(cached.source_start_frame, 4_800);
        assert_eq!(cached.source_end_frame, 96_000);
        assert_eq!(cached.duration_frames, 91_200);
        assert_eq!(cached.duration_sample_rate, 48_000);
        assert_eq!(cached.start_tick, 960);
        assert_eq!(cached.fade_in_frames, 0);
        assert_eq!(cached.fade_out_frames, 0);
        assert_eq!(cached.gain_db, 0.0);
        assert_eq!(cached.pan, 0.0);
        assert_eq!(cached.take_variant, GraphTakeVariant::Raw);
        assert!(!cached.loop_enabled);
        assert!(!cached.muted);
        assert_eq!(graph.mixdown.musical_end_tick, 1_920);
        assert_eq!(graph.automation.len(), 1);
        assert_eq!(
            graph.automation[0].target,
            AutomationTarget::DeviceParameter {
                device_id: "device:fx".try_into().unwrap(),
                parameter_id: "Threshold".into(),
            }
        );
    }

    #[test]
    fn monitors_audio_input_only_for_audio_tracks_that_request_it() {
        // Arrange
        let cases = [
            (TrackKind::Audio, MonitoringState::Off, true, false),
            (TrackKind::Audio, MonitoringState::Auto, false, false),
            (TrackKind::Audio, MonitoringState::Auto, true, true),
            (TrackKind::Audio, MonitoringState::On, false, true),
            (TrackKind::Instrument, MonitoringState::On, true, false),
        ];

        for (kind, monitoring, armed, expected) in cases {
            let work = TrackWork {
                monitoring,
                armed,
                ..TrackWork::default()
            };

            // Act
            let monitor_input = monitors_audio_input(kind, &work);

            // Assert
            assert_eq!(
                monitor_input, expected,
                "{kind:?} {monitoring:?} armed={armed}"
            );
        }
    }

    #[test]
    fn excludes_unresolved_and_disabled_resources_with_ordered_diagnostics() {
        #[derive(Clone, Copy)]
        enum MissingDevice {
            Plugin,
            Vst3Instrument,
            BuiltInPreset,
        }

        let cases = [
            ("plugin", MissingDevice::Plugin, "device:missing"),
            (
                "VST3 instrument",
                MissingDevice::Vst3Instrument,
                "instrument:missing-vst",
            ),
            (
                "built-in preset",
                MissingDevice::BuiltInPreset,
                "instrument:missing-preset",
            ),
        ];

        for (label, missing_device, expected_id) in cases {
            let mut session = CreativeSession::new(1);
            let mut track =
                Track::instrument("track:instrument".try_into().unwrap(), "Keys".into());
            match missing_device {
                MissingDevice::Plugin => track.effects.push(plugin_device(
                    "device:missing",
                    "Missing",
                    "missing.vst3",
                    false,
                )),
                MissingDevice::Vst3Instrument => {
                    track.instrument = Some(
                        TrackInstrument::vst3(
                            "instrument:missing-vst".try_into().unwrap(),
                            "Missing VST".into(),
                            "missing-instrument.vst3".into(),
                        )
                        .unwrap(),
                    );
                }
                MissingDevice::BuiltInPreset => {
                    track.instrument = Some(
                        TrackInstrument::built_in(
                            "instrument:missing-preset".try_into().unwrap(),
                            "Missing preset".into(),
                            "not-resolved".into(),
                            "{}".into(),
                        )
                        .unwrap(),
                    );
                }
            }
            track.effects.push(plugin_device(
                "device:disabled",
                "Disabled",
                "absent.vst3",
                true,
            ));
            session.arrangement.tracks.push(track);
            let asset_id = riffra_core::mint_asset_id();
            session.arrangement.audio_clips.push(AudioClip::full_source(
                "clip:missing".try_into().unwrap(),
                "Missing".into(),
                "track:instrument".try_into().unwrap(),
                asset_id,
                riffra_core::TimelineTick(0),
                48_000,
                48_000,
            ));
            let mut disabled_vst = Track::instrument(
                "track:disabled-vst".try_into().unwrap(),
                "Disabled VST".into(),
            );
            disabled_vst.instrument = Some(
                TrackInstrument::vst3(
                    "instrument:disabled".try_into().unwrap(),
                    "Disabled".into(),
                    "absent.vst3".into(),
                )
                .unwrap(),
            );
            if let Some(plugin) = disabled_vst
                .instrument
                .as_mut()
                .and_then(TrackInstrument::as_vst3_mut)
            {
                plugin.disabled_placeholder = true;
            }
            session.arrangement.tracks.push(disabled_vst);

            let (graph, diagnostics) =
                project_graph(&session, &WorkState::for_song(&session), &resources()).unwrap();

            assert_eq!(graph.tracks[0].instrument, None, "{label}");
            assert!(graph.tracks[0].effects.is_empty(), "{label}");
            assert_eq!(graph.tracks[1].instrument, None, "{label}");
            assert_eq!(
                diagnostics
                    .unavailable_clip_ids
                    .iter()
                    .map(|id| id.as_str())
                    .collect::<Vec<_>>(),
                ["clip:missing"],
                "{label}"
            );
            assert_eq!(
                diagnostics
                    .missing_device_ids
                    .iter()
                    .map(|id| id.as_str())
                    .collect::<Vec<_>>(),
                [expected_id],
                "{label}"
            );
        }
    }

    #[test]
    fn excludes_plugins_quarantined_after_an_audio_engine_crash() {
        // Arrange: a canonical Track holds a crashed effect next to a healthy
        // instrument. Quarantine is runtime-only and must not edit the Session.
        let mut session = CreativeSession::new(1);
        let mut track = Track::instrument("track:keys".try_into().unwrap(), "Keys".into());
        track.instrument = Some(
            TrackInstrument::vst3(
                "instrument:keys".try_into().unwrap(),
                "Keys".into(),
                "instrument.vst3".into(),
            )
            .unwrap(),
        );
        track
            .effects
            .push(plugin_device("device:fx", "FX", "fx.vst3", false));
        session.arrangement.tracks.push(track);
        let mut quarantined = resources();
        quarantined.quarantined_plugin_paths = vec!["fx.vst3".into()];

        // Act
        let (graph, diagnostics) =
            project_graph(&session, &WorkState::for_song(&session), &quarantined).unwrap();

        // Assert
        assert!(graph.tracks[0].instrument.is_some());
        assert!(graph.tracks[0].effects.is_empty());
        assert_eq!(
            diagnostics
                .quarantined_device_ids
                .iter()
                .map(|id| id.as_str())
                .collect::<Vec<_>>(),
            ["device:fx"]
        );
        assert!(diagnostics.missing_device_ids.is_empty());
        assert_eq!(session.arrangement.tracks[0].effects.len(), 1);
        assert!(session.arrangement.tracks[0].instrument.is_some());
    }

    #[test]
    fn excludes_sidechain_routes_to_missing_effects_and_their_automation() {
        // Arrange
        let mut session = CreativeSession::new(1);
        session.arrangement.tracks.push(Track::audio(
            "track:source".try_into().unwrap(),
            "Source".into(),
        ));
        let mut target = Track::audio("track:target".try_into().unwrap(), "Target".into());
        target.effects.push(plugin_device(
            "device:missing",
            "Missing",
            "missing.vst3",
            false,
        ));
        target.effects.push(plugin_device(
            "device:available",
            "Available",
            "fx.vst3",
            false,
        ));
        session.arrangement.tracks.push(target);
        session.arrangement.mixer.sidechain_sends = vec![
            riffra_core::SidechainSend {
                id: "sidechain:missing".try_into().unwrap(),
                source_track_id: "track:source".try_into().unwrap(),
                target_device_id: "device:missing".try_into().unwrap(),
                level_db: -6.0,
                position: riffra_core::SendPosition::PostFader,
                enabled: true,
            },
            riffra_core::SidechainSend {
                id: "sidechain:available".try_into().unwrap(),
                source_track_id: "track:source".try_into().unwrap(),
                target_device_id: "device:available".try_into().unwrap(),
                level_db: -6.0,
                position: riffra_core::SendPosition::PostFader,
                enabled: true,
            },
        ];
        session.arrangement.automation_lanes = ["sidechain:missing", "sidechain:available"]
            .into_iter()
            .map(|sidechain_send_id| AutomationLane {
                id: format!("lane:{sidechain_send_id}").try_into().unwrap(),
                target: AutomationTarget::SidechainSendLevel {
                    sidechain_send_id: sidechain_send_id.try_into().unwrap(),
                },
                interpolation: riffra_core::AutomationInterpolation::Linear,
                points: vec![AutomationPoint {
                    id: format!("point:{sidechain_send_id}"),
                    tick: riffra_core::TimelineTick(0),
                    value: -6.0,
                }],
            })
            .collect();

        // Act
        let (graph, diagnostics) =
            project_graph(&session, &WorkState::for_song(&session), &resources()).unwrap();

        // Assert
        assert_eq!(
            diagnostics
                .missing_device_ids
                .iter()
                .map(|id| id.as_str())
                .collect::<Vec<_>>(),
            ["device:missing"]
        );
        assert_eq!(
            graph.mixer.sidechain_sends,
            [session.arrangement.mixer.sidechain_sends[1].clone()]
        );
        assert_eq!(graph.automation.len(), 1);
        assert_eq!(
            graph.automation[0].target,
            AutomationTarget::SidechainSendLevel {
                sidechain_send_id: "sidechain:available".try_into().unwrap()
            }
        );
    }

    #[test]
    fn keeps_bypassed_effects_while_omitting_bypassed_instruments() {
        // Arrange
        let mut session = CreativeSession::new(1);
        session.arrangement.tracks.push(Track::audio(
            "track:source".try_into().unwrap(),
            "Source".into(),
        ));

        let mut bypassed_instrument_track =
            Track::instrument("track:keys".try_into().unwrap(), "Keys".into());
        let mut bypassed_vst3 = TrackInstrument::vst3(
            "instrument:vst3".try_into().unwrap(),
            "VST".into(),
            "instrument.vst3".into(),
        )
        .unwrap();
        bypassed_vst3.bypassed = true;
        bypassed_instrument_track.instrument = Some(bypassed_vst3);
        bypassed_instrument_track.external_audio_source_track_ids =
            vec!["track:source".try_into().unwrap()];
        session.arrangement.tracks.push(bypassed_instrument_track);

        let mut bypassed_internal_track =
            Track::instrument("track:drums".try_into().unwrap(), "Drums".into());
        let mut bypassed_internal = TrackInstrument::built_in(
            "instrument:internal".try_into().unwrap(),
            "Internal".into(),
            "preset".into(),
            "{\"schemaVersion\":1}".into(),
        )
        .unwrap();
        bypassed_internal.bypassed = true;
        bypassed_internal_track.instrument = Some(bypassed_internal);
        session.arrangement.tracks.push(bypassed_internal_track);

        let mut target = Track::audio("track:target".try_into().unwrap(), "Target".into());
        let mut bypassed_effect = plugin_device("device:bypassed", "Bypassed", "fx.vst3", false);
        bypassed_effect.bypassed = true;
        target.effects.push(bypassed_effect);
        target.effects.push(plugin_device(
            "device:available",
            "Available",
            "fx.vst3",
            false,
        ));
        session.arrangement.tracks.push(target);

        session.arrangement.mixer.sidechain_sends = [
            ("sidechain:bypassed", "device:bypassed"),
            ("sidechain:available", "device:available"),
        ]
        .into_iter()
        .map(|(id, target_device_id)| riffra_core::SidechainSend {
            id: id.try_into().unwrap(),
            source_track_id: "track:source".try_into().unwrap(),
            target_device_id: target_device_id.try_into().unwrap(),
            level_db: -6.0,
            position: riffra_core::SendPosition::PostFader,
            enabled: true,
        })
        .collect();
        session.arrangement.automation_lanes = [
            (
                "lane:bypassed-instrument",
                AutomationTarget::DeviceParameter {
                    device_id: "instrument:vst3".try_into().unwrap(),
                    parameter_id: "Gain".into(),
                },
            ),
            (
                "lane:bypassed-effect",
                AutomationTarget::DeviceParameter {
                    device_id: "device:bypassed".try_into().unwrap(),
                    parameter_id: "Threshold".into(),
                },
            ),
            (
                "lane:available",
                AutomationTarget::DeviceParameter {
                    device_id: "device:available".try_into().unwrap(),
                    parameter_id: "Threshold".into(),
                },
            ),
        ]
        .into_iter()
        .map(|(id, target)| AutomationLane {
            id: id.try_into().unwrap(),
            target,
            interpolation: riffra_core::AutomationInterpolation::Linear,
            points: vec![AutomationPoint {
                id: format!("point:{id}"),
                tick: riffra_core::TimelineTick(0),
                value: 0.5,
            }],
        })
        .collect();

        // Act
        let (graph, diagnostics) =
            project_graph(&session, &WorkState::for_song(&session), &resources()).unwrap();

        // Assert
        assert!(diagnostics.missing_device_ids.is_empty());
        let keys = graph
            .tracks
            .iter()
            .find(|track| track.id.as_str() == "track:keys")
            .unwrap();
        assert!(keys.instrument.is_none());
        assert!(keys.external_audio_source_track_ids.is_empty());
        let drums = graph
            .tracks
            .iter()
            .find(|track| track.id.as_str() == "track:drums")
            .unwrap();
        assert!(drums.instrument.is_none());
        let target = graph
            .tracks
            .iter()
            .find(|track| track.id.as_str() == "track:target")
            .unwrap();
        assert_eq!(
            target
                .effects
                .iter()
                .map(|effect| match effect {
                    GraphEffectDevice::Vst3 { id, state, .. } => (id.as_str(), state.bypassed),
                    GraphEffectDevice::Internal { .. } => panic!("unexpected internal effect"),
                })
                .collect::<Vec<_>>(),
            [("device:bypassed", true), ("device:available", false)]
        );
        assert_eq!(
            graph
                .mixer
                .sidechain_sends
                .iter()
                .map(|send| send.id.as_str())
                .collect::<Vec<_>>(),
            ["sidechain:bypassed", "sidechain:available"]
        );
        assert_eq!(
            graph
                .automation
                .iter()
                .map(|lane| {
                    if let AutomationTarget::DeviceParameter { device_id, .. } = &lane.target {
                        device_id.as_str()
                    } else {
                        panic!("unexpected automation target")
                    }
                })
                .collect::<Vec<_>>(),
            ["device:bypassed", "device:available"]
        );
    }
}
