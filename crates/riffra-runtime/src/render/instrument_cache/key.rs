//! Which Track instruments are cached, and the content key that names their audio.

use super::super::SharedRenderConditions;
use riffra_core::{
    AutomationInterpolation, AutomationLane, AutomationPoint, AutomationTarget, CreativeSession,
    FrameRange, InstrumentControlEvent, InstrumentControlEventKind, InstrumentKeyswitch,
    InstrumentMidiSettings, MidiClip, MidiEvent, MidiEventKind, MidiNote, PlayableNotes,
    ProjectTimebase, TempoChange, TimeSignatureChange, Track, TrackId, TrackInstrument,
    TrackInstrumentSource, TrackKind, Vst3Plugin,
};
use serde::Serialize;
use std::{path::Path, sync::Arc};

const CACHE_SCHEMA_VERSION: u32 = 2;
/// Audio synthesized beyond each end of the required range. The start of a range is rounded to a
/// tick, so the same range asks for slightly different frames when PPQ changes.
const RANGE_MARGIN_SECONDS: f64 = 0.1;

/// Audio one render plays from a cached instrument and the range synthesized to provide it.
/// Frames are counted from the start of the song.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::render) struct SynthesisRange {
    /// Tick the render starts processing from.
    pub(in crate::render) play_start_tick: u64,
    /// Frames the render plays, starting at `play_start_tick`.
    pub(in crate::render) required: FrameRange,
    pub(in crate::render) synthesis_start_tick: u64,
    pub(in crate::render) end_tick: u64,
    pub(in crate::render) synthesis_tail_seconds: f64,
    /// Frames a synthesis of this range writes.
    pub(in crate::render) synthesized: FrameRange,
    pub(in crate::render) sample_rate: u32,
}

impl SynthesisRange {
    fn new(timebase: &ProjectTimebase, conditions: &SharedRenderConditions) -> Self {
        let sample_rate = conditions.sample_rate;
        let play_start_tick = conditions.process_start_tick;
        let end_tick = conditions.end_tick;
        let frame_at = |tick| timebase.ticks_to_frames_between(0, tick, sample_rate);
        let end_frame = |tail_seconds: f64| {
            frame_at(end_tick)
                .saturating_add((tail_seconds * f64::from(sample_rate)).round() as u64)
        };
        let synthesis_start_tick = timebase
            .seconds_to_ticks(timebase.ticks_to_seconds(play_start_tick) - RANGE_MARGIN_SECONDS)
            .0
            .min(play_start_tick);
        let tail_seconds = conditions.tail_seconds.max(0.0);
        let synthesis_tail_seconds = tail_seconds + RANGE_MARGIN_SECONDS;
        Self {
            play_start_tick,
            required: FrameRange {
                start: frame_at(play_start_tick),
                end: end_frame(tail_seconds),
            },
            synthesis_start_tick,
            end_tick,
            synthesis_tail_seconds,
            synthesized: FrameRange {
                start: frame_at(synthesis_start_tick),
                end: end_frame(synthesis_tail_seconds),
            },
            sample_rate,
        }
    }
}

/// One Track whose Pre-FX instrument audio a render plays from the cache.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::render) struct CachedTrackSpec {
    pub(in crate::render) track_id: TrackId,
    pub(in crate::render) track_name: String,
    pub(in crate::render) cache_key: String,
    pub(in crate::render) range: SynthesisRange,
    pub(in crate::render) warm_up_seconds: f64,
    pub(in crate::render) plugin_name: String,
}

/// Lists the Tracks whose Pre-FX instrument output belongs in the project cache.
///
/// # Errors
/// Returns an error when the plugin catalog cannot be read or a plugin state or
/// cache key cannot be encoded.
pub(in crate::render) fn cache_targets(
    session: &CreativeSession,
    data_root: &Path,
    conditions: &SharedRenderConditions,
) -> Result<Vec<CachedTrackSpec>, String> {
    let catalog = riffra_catalog::plugins::load(data_root)
        .map_err(|error| format!("plugin catalog could not be read: {error}"))?;
    let range = SynthesisRange::new(&session.arrangement.timebase, conditions);
    session
        .arrangement
        .tracks
        .iter()
        .filter_map(|track| track_target(session, track, &catalog, &range).transpose())
        .collect()
}

fn track_target(
    session: &CreativeSession,
    track: &Track,
    catalog: &[riffra_api::output::PluginEntry],
    range: &SynthesisRange,
) -> Result<Option<CachedTrackSpec>, String> {
    if track.kind != TrackKind::Instrument || !track.external_audio_source_track_ids.is_empty() {
        return Ok(None);
    }
    let Some(instrument) = track.instrument.as_ref() else {
        return Ok(None);
    };
    let TrackInstrument {
        id: instrument_id,
        name: _,
        bypassed,
        source,
        midi,
    } = instrument;
    if *bypassed {
        return Ok(None);
    }
    let TrackInstrumentSource::Vst3(plugin) = source else {
        return Ok(None);
    };
    let Vst3Plugin {
        path,
        plugin_identifier,
        parameter_values,
        state_data,
        program_index: _,
        disabled_placeholder,
    } = plugin;
    if *disabled_placeholder {
        return Ok(None);
    }
    let Some(entry) = riffra_catalog::plugins::catalog::catalog_entry_for_plugin(
        catalog,
        path,
        plugin_identifier.as_deref(),
    ) else {
        return Ok(None);
    };
    let Some(warm_up_seconds) = entry.realtime_warm_up_seconds else {
        return Ok(None);
    };
    let cache_key = cache_key(TrackCacheInput {
        session,
        track,
        instrument_id,
        catalog_entry: entry,
        parameter_values,
        state_data,
        midi,
        plays_own_score: entry.plays_own_score,
        sample_rate: range.sample_rate,
    })?;
    Ok(Some(CachedTrackSpec {
        track_id: track.id.clone(),
        track_name: track.name.clone(),
        cache_key,
        range: *range,
        warm_up_seconds,
        plugin_name: entry.name.clone(),
    }))
}

#[derive(Clone, Copy)]
struct TrackCacheInput<'a> {
    session: &'a CreativeSession,
    track: &'a Track,
    instrument_id: &'a riffra_core::DeviceId,
    catalog_entry: &'a riffra_api::output::PluginEntry,
    parameter_values: &'a [f32],
    state_data: &'a Option<Arc<str>>,
    midi: &'a InstrumentMidiSettings,
    plays_own_score: bool,
    sample_rate: u32,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CacheKey<'a> {
    schema_version: u32,
    catalog_path: &'a str,
    catalog_identifier: &'a Option<String>,
    plugin_version: &'a Option<String>,
    plugin_modified_at_ms: Option<u64>,
    state_hash: Option<String>,
    parameter_values: &'a [f32],
    plays_own_score: bool,
    midi: MidiSettingsKey<'a>,
    midi_clips: Option<Vec<MidiClipKey<'a>>>,
    automation: Vec<AutomationLaneKey<'a>>,
    timebase: TimebaseKey,
    sample_rate: u32,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MidiSettingsKey<'a> {
    transpose_semitones: i16,
    playable_notes: Option<PlayableNotesKey>,
    keyswitches: Vec<KeyswitchKey<'a>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
enum PlayableNotesKey {
    Range { start: u8, end: u8 },
    Set { notes: Vec<u8> },
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct KeyswitchKey<'a> {
    note: u8,
    name: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MidiClipKey<'a> {
    start_tick: u64,
    duration_ticks: u64,
    loop_enabled: bool,
    notes: Vec<MidiNoteKey<'a>>,
    events: Vec<MidiEventKey<'a>>,
    instrument_control_events: Vec<InstrumentControlEventKey>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MidiNoteKey<'a> {
    lyric: Option<&'a str>,
    note: u8,
    start_tick: u64,
    duration_ticks: u64,
    velocity: u8,
    channel: u8,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MidiEventKey<'a> {
    kind: &'a MidiEventKind,
    tick: u64,
    channel: u8,
    data1: u8,
    data2: u8,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct InstrumentControlEventKey {
    tick: u64,
    source_order: u32,
    kind: InstrumentControlEventKind,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AutomationLaneKey<'a> {
    parameter_id: &'a str,
    interpolation: &'a AutomationInterpolation,
    points: Vec<AutomationPointKey>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AutomationPointKey {
    tick: u64,
    value: f64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TimebaseKey {
    ppq: u64,
    tempo_changes: Vec<TempoChange>,
    time_signature_changes: Vec<TimeSignatureChange>,
}

impl CacheKey<'_> {
    /// Divides PPQ and every tick by their greatest common divisor, so the same musical
    /// positions give the same key at any PPQ.
    fn normalize_ticks(&mut self) {
        let mut unit = 0;
        self.for_each_tick(&mut |tick| unit = greatest_common_divisor(unit, *tick));
        let unit = unit.max(1);
        self.for_each_tick(&mut |tick| *tick /= unit);
    }

    fn for_each_tick(&mut self, visit: &mut impl FnMut(&mut u64)) {
        let Self {
            schema_version: _,
            catalog_path: _,
            catalog_identifier: _,
            plugin_version: _,
            plugin_modified_at_ms: _,
            state_hash: _,
            parameter_values: _,
            plays_own_score: _,
            midi: _,
            midi_clips,
            automation,
            timebase:
                TimebaseKey {
                    ppq,
                    tempo_changes,
                    time_signature_changes,
                },
            sample_rate: _,
        } = self;
        visit(ppq);
        for TempoChange { tick, bpm: _ } in tempo_changes {
            visit(tick);
        }
        for TimeSignatureChange {
            tick,
            numerator: _,
            denominator: _,
        } in time_signature_changes
        {
            visit(tick);
        }
        for AutomationLaneKey {
            parameter_id: _,
            interpolation: _,
            points,
        } in automation
        {
            for AutomationPointKey { tick, value: _ } in points {
                visit(tick);
            }
        }
        for clip in midi_clips.iter_mut().flatten() {
            clip.for_each_tick(visit);
        }
    }
}

impl MidiClipKey<'_> {
    fn for_each_tick(&mut self, visit: &mut impl FnMut(&mut u64)) {
        let Self {
            start_tick,
            duration_ticks,
            loop_enabled: _,
            notes,
            events,
            instrument_control_events,
        } = self;
        visit(start_tick);
        visit(duration_ticks);
        for MidiNoteKey {
            lyric: _,
            note: _,
            start_tick,
            duration_ticks,
            velocity: _,
            channel: _,
        } in notes
        {
            visit(start_tick);
            visit(duration_ticks);
        }
        for MidiEventKey {
            kind: _,
            tick,
            channel: _,
            data1: _,
            data2: _,
        } in events
        {
            visit(tick);
        }
        for InstrumentControlEventKey {
            tick,
            source_order: _,
            kind,
        } in instrument_control_events
        {
            visit(tick);
            match kind {
                InstrumentControlEventKind::ParameterRamp {
                    parameter: _,
                    from_value: _,
                    to_value: _,
                    duration_ticks,
                } => visit(duration_ticks),
                InstrumentControlEventKind::SustainPedal { .. }
                | InstrumentControlEventKind::PitchBend { .. }
                | InstrumentControlEventKind::ModWheel { .. }
                | InstrumentControlEventKind::Aftertouch { .. }
                | InstrumentControlEventKind::ParameterChange { .. }
                | InstrumentControlEventKind::KeySwitch { .. }
                | InstrumentControlEventKind::ControlChange { .. } => {}
            }
        }
    }
}

fn greatest_common_divisor(mut left: u64, mut right: u64) -> u64 {
    while right != 0 {
        (left, right) = (right, left % right);
    }
    left
}

fn cache_key(input: TrackCacheInput<'_>) -> Result<String, String> {
    let TrackCacheInput {
        session,
        track,
        instrument_id,
        catalog_entry,
        parameter_values,
        state_data,
        midi,
        plays_own_score,
        sample_rate,
    } = input;
    let state_hash = match state_data.as_ref() {
        Some(state) => Some(
            riffra_host::runtime_state::plugin_state_hash(state)
                .map_err(|error| format!("plugin state could not be hashed: {error}"))?,
        ),
        None => None,
    };
    let midi_clips = if plays_own_score {
        None
    } else {
        Some(
            session
                .arrangement
                .midi_clips
                .iter()
                .filter(|clip| clip.track_id == track.id && !clip.muted)
                .map(midi_clip_key)
                .collect(),
        )
    };
    let automation = session
        .arrangement
        .automation_lanes
        .iter()
        .filter_map(|lane| automation_lane_key(lane, instrument_id))
        .collect();
    let mut key = CacheKey {
        schema_version: CACHE_SCHEMA_VERSION,
        catalog_path: &catalog_entry.path,
        catalog_identifier: &catalog_entry.identifier,
        plugin_version: &catalog_entry.version,
        plugin_modified_at_ms: catalog_entry.modified_at_ms,
        state_hash,
        parameter_values,
        plays_own_score,
        midi: midi_settings_key(midi),
        midi_clips,
        automation,
        timebase: timebase_key(&session.arrangement.timebase),
        sample_rate,
    };
    key.normalize_ticks();
    let payload = serde_json::to_vec(&key)
        .map_err(|error| format!("track instrument cache key could not be encoded: {error}"))?;
    Ok(riffra_host::sha256_hex(&payload))
}

fn midi_settings_key(settings: &InstrumentMidiSettings) -> MidiSettingsKey<'_> {
    let InstrumentMidiSettings {
        transpose_semitones,
        playable_notes,
        keyswitches,
    } = settings;
    let playable_notes = match playable_notes {
        None => None,
        Some(PlayableNotes::Range { start, end }) => Some(PlayableNotesKey::Range {
            start: *start,
            end: *end,
        }),
        Some(PlayableNotes::Set { notes }) => {
            let mut notes = notes.clone();
            notes.sort_unstable();
            Some(PlayableNotesKey::Set { notes })
        }
    };
    let mut keyswitches = keyswitches
        .iter()
        .map(|keyswitch| {
            let InstrumentKeyswitch { note, name } = keyswitch;
            KeyswitchKey {
                note: *note,
                name: name.as_str(),
            }
        })
        .collect::<Vec<_>>();
    keyswitches.sort_unstable_by(|left, right| {
        left.note
            .cmp(&right.note)
            .then_with(|| left.name.cmp(right.name))
    });
    MidiSettingsKey {
        transpose_semitones: *transpose_semitones,
        playable_notes,
        keyswitches,
    }
}

fn midi_clip_key(clip: &MidiClip) -> MidiClipKey<'_> {
    let MidiClip {
        id: _,
        name: _,
        track_id: _,
        asset_id: _,
        start_tick,
        duration_ticks,
        notes,
        events,
        instrument_control_events,
        muted: _,
        loop_enabled,
        recording_take_id: _,
    } = clip;
    MidiClipKey {
        start_tick: start_tick.0,
        duration_ticks: *duration_ticks,
        loop_enabled: *loop_enabled,
        notes: notes
            .iter()
            .map(|note| {
                let MidiNote {
                    lyric,
                    id: _,
                    note,
                    start_tick,
                    duration_ticks,
                    velocity,
                    channel,
                } = note;
                MidiNoteKey {
                    lyric: lyric.as_deref(),
                    note: *note,
                    start_tick: start_tick.0,
                    duration_ticks: *duration_ticks,
                    velocity: *velocity,
                    channel: *channel,
                }
            })
            .collect(),
        events: events
            .iter()
            .map(|event| {
                let MidiEvent {
                    id: _,
                    kind,
                    tick,
                    channel,
                    data1,
                    data2,
                } = event;
                MidiEventKey {
                    kind,
                    tick: tick.0,
                    channel: *channel,
                    data1: *data1,
                    data2: *data2,
                }
            })
            .collect(),
        instrument_control_events: instrument_control_events
            .iter()
            .map(|event| {
                let InstrumentControlEvent {
                    id: _,
                    tick,
                    source_order,
                    kind,
                } = event;
                InstrumentControlEventKey {
                    tick: tick.0,
                    source_order: *source_order,
                    kind: kind.clone(),
                }
            })
            .collect(),
    }
}

fn automation_lane_key<'a>(
    lane: &'a AutomationLane,
    device_id: &riffra_core::DeviceId,
) -> Option<AutomationLaneKey<'a>> {
    let AutomationLane {
        id: _,
        target,
        interpolation,
        points,
    } = lane;
    let AutomationTarget::DeviceParameter {
        device_id: lane_device,
        parameter_id,
    } = target
    else {
        return None;
    };
    (lane_device == device_id).then(|| AutomationLaneKey {
        parameter_id: parameter_id.as_str(),
        interpolation,
        points: points
            .iter()
            .map(|point| {
                let AutomationPoint { id: _, tick, value } = point;
                AutomationPointKey {
                    tick: tick.0,
                    value: *value,
                }
            })
            .collect(),
    })
}

fn timebase_key(timebase: &ProjectTimebase) -> TimebaseKey {
    let ProjectTimebase {
        ppq,
        tempo_changes,
        time_signature_changes,
    } = timebase;
    TimebaseKey {
        ppq: u64::from(*ppq),
        tempo_changes: tempo_changes.clone(),
        time_signature_changes: time_signature_changes.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use riffra_api::output::{PluginEntry, PluginFormat, PluginRole, PluginScanState, ScanReport};
    use riffra_core::{
        EffectDevice, InternalEffect, InternalEffectType, MidiEvent, MidiEventKind, MidiNote,
        TimelineTick,
    };
    use std::sync::Arc;
    use std::{fs, path::PathBuf};

    struct TestProject {
        root: PathBuf,
        plugin_path: PathBuf,
    }

    impl TestProject {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!(
                "riffra-track-instrument-cache-{}",
                riffra_core::new_instance_id()
            ));
            let plugin_path = root.join("Voice.vst3");
            fs::create_dir_all(&root).unwrap();
            fs::write(&plugin_path, b"plugin").unwrap();
            Self { root, plugin_path }
        }
    }

    impl Drop for TestProject {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    fn catalog_entry(
        path: &Path,
        warm_up_seconds: Option<f64>,
        plays_own_score: bool,
    ) -> PluginEntry {
        PluginEntry {
            id: "vst3-voice".into(),
            name: "Voice".into(),
            vendor: None,
            version: None,
            identifier: Some("com.test.voice".into()),
            format: PluginFormat::Vst3,
            role: Some(PluginRole::Instrument),
            path: path.to_string_lossy().into_owned(),
            bundle: false,
            modified_at_ms: None,
            scan_state: PluginScanState::Validated,
            realtime_warm_up_seconds: warm_up_seconds,
            plays_own_score,
        }
    }

    fn save_catalog(root: &Path, plugins: Vec<PluginEntry>) {
        riffra_catalog::plugins::save(
            root,
            &ScanReport {
                root: root.to_string_lossy().into_owned(),
                started_at_ms: 0,
                finished_at_ms: 0,
                plugins,
                issues: Vec::new(),
            },
        )
        .unwrap();
    }

    fn voice_track_id() -> TrackId {
        "track:voice".try_into().unwrap()
    }

    fn voice_session(project: &TestProject) -> CreativeSession {
        let mut session = CreativeSession::new(1);
        let mut track = Track::instrument(voice_track_id(), "Voice".into());
        let mut instrument = TrackInstrument::vst3_with_identifier(
            "instrument:voice".try_into().unwrap(),
            "Voice".into(),
            project.plugin_path.to_string_lossy().into_owned(),
            Some("com.test.voice".into()),
        )
        .unwrap();
        let plugin = instrument.as_vst3_mut().unwrap();
        plugin.state_data = Some(Arc::from("c3RhdGUtdjE="));
        plugin.parameter_values = vec![0.5, 0.25];
        track.instrument = Some(instrument);
        session.arrangement.tracks.push(track);
        session.arrangement.midi_clips.push(MidiClip {
            id: "clip:voice".try_into().unwrap(),
            name: "Voice".into(),
            track_id: voice_track_id(),
            asset_id: None,
            start_tick: TimelineTick(0),
            duration_ticks: 1_920,
            notes: vec![MidiNote {
                lyric: Some("la".into()),
                id: "note:voice".into(),
                note: 60,
                start_tick: TimelineTick(0),
                duration_ticks: 480,
                velocity: 100,
                channel: 1,
            }],
            events: vec![MidiEvent {
                id: "event:voice".into(),
                kind: MidiEventKind::ControlChange,
                tick: TimelineTick(240),
                channel: 1,
                data1: 7,
                data2: 64,
            }],
            instrument_control_events: Vec::new(),
            muted: false,
            loop_enabled: false,
            recording_take_id: None,
        });
        session
    }

    fn conditions(start_tick: u64, end_tick: u64) -> SharedRenderConditions {
        SharedRenderConditions {
            process_start_tick: start_tick,
            start_tick,
            end_tick,
            tail_seconds: 0.5,
            block_size: 512,
            sample_rate: 48_000,
        }
    }

    fn only_target(
        session: &CreativeSession,
        project: &TestProject,
        conditions: &SharedRenderConditions,
    ) -> CachedTrackSpec {
        let mut targets = cache_targets(session, &project.root, conditions).unwrap();
        assert_eq!(targets.len(), 1);
        targets.remove(0)
    }

    #[test]
    fn keys_what_the_instrument_plays_and_nothing_else() {
        // Arrange
        let project = TestProject::new();
        let entry = catalog_entry(&project.plugin_path, Some(2.0), false);
        save_catalog(&project.root, vec![entry.clone()]);
        let session = voice_session(&project);
        let key_of = |session: &CreativeSession| {
            only_target(session, &project, &conditions(0, 1_920)).cache_key
        };
        let changed = |change: &dyn Fn(&mut CreativeSession)| {
            let mut session = session.clone();
            change(&mut session);
            key_of(&session)
        };

        // Act
        let key = key_of(&session);

        // Assert
        assert_eq!(
            only_target(&session, &project, &conditions(960, 7_680)).cache_key,
            key
        );
        assert_eq!(
            changed(&|session| {
                let track = &mut session.arrangement.tracks[0];
                track.gain_db = -6.0;
                track.pan = 0.5;
                track.effects.push(
                    EffectDevice::internal(
                        "device:eq".try_into().unwrap(),
                        "EQ".into(),
                        InternalEffect::new(InternalEffectType::Eq),
                    )
                    .unwrap(),
                );
            }),
            key
        );
        assert_ne!(
            changed(&|session| {
                session.arrangement.tracks[0]
                    .instrument
                    .as_mut()
                    .and_then(TrackInstrument::as_vst3_mut)
                    .unwrap()
                    .state_data = Some(Arc::from("c3RhdGUtdjI="));
            }),
            key
        );
        assert_ne!(
            changed(&|session| session.arrangement.timebase.tempo_changes[0].bpm = 90.0),
            key
        );
        let change_note =
            |session: &mut CreativeSession| session.arrangement.midi_clips[0].notes[0].note = 61;
        assert_ne!(changed(&change_note), key);
        for updated in [
            PluginEntry {
                version: Some("1.1".into()),
                ..entry.clone()
            },
            PluginEntry {
                modified_at_ms: Some(5),
                ..entry.clone()
            },
        ] {
            save_catalog(&project.root, vec![updated]);
            assert_ne!(key_of(&session), key);
        }

        // A plugin that owns its score ignores MIDI clip content.
        save_catalog(
            &project.root,
            vec![catalog_entry(&project.plugin_path, Some(2.0), true)],
        );
        assert_ne!(key_of(&session), key);
        assert_eq!(key_of(&session), changed(&change_note));
    }

    #[test]
    fn the_same_music_at_another_ppq_reuses_the_audio() {
        // Arrange: every kind of tick a key holds, and a tempo that puts ticks between frames.
        let project = TestProject::new();
        save_catalog(
            &project.root,
            vec![catalog_entry(&project.plugin_path, Some(2.0), false)],
        );
        let song = |ppq: u32| {
            let scale = |tick: u64| TimelineTick(tick * u64::from(ppq) / 480);
            let mut session = voice_session(&project);
            let arrangement = &mut session.arrangement;
            arrangement.timebase = ProjectTimebase {
                ppq,
                tempo_changes: vec![
                    TempoChange { tick: 0, bpm: 97.0 },
                    TempoChange {
                        tick: scale(1_920).0,
                        bpm: 131.37,
                    },
                ],
                time_signature_changes: vec![
                    TimeSignatureChange {
                        tick: 0,
                        numerator: 4,
                        denominator: 4,
                    },
                    TimeSignatureChange {
                        tick: scale(1_920).0,
                        numerator: 3,
                        denominator: 4,
                    },
                ],
            };
            let clip = &mut arrangement.midi_clips[0];
            clip.start_tick = scale(480);
            clip.duration_ticks = scale(1_920).0;
            clip.notes[0].start_tick = scale(120);
            clip.notes[0].duration_ticks = scale(360).0;
            clip.events[0].tick = scale(240);
            clip.instrument_control_events = vec![InstrumentControlEvent {
                id: "control:ramp".into(),
                tick: scale(60),
                source_order: 0,
                kind: InstrumentControlEventKind::ParameterRamp {
                    parameter: "tone".into(),
                    from_value: 0.0,
                    to_value: 1.0,
                    duration_ticks: scale(300).0,
                },
            }];
            arrangement.automation_lanes = vec![AutomationLane {
                id: "lane:voice".try_into().unwrap(),
                target: AutomationTarget::DeviceParameter {
                    device_id: "instrument:voice".try_into().unwrap(),
                    parameter_id: "Gain".into(),
                },
                interpolation: AutomationInterpolation::Linear,
                points: vec![AutomationPoint {
                    id: "point:voice".into(),
                    tick: scale(720),
                    value: 0.5,
                }],
            }];
            session
        };
        let render_range = |session: &CreativeSession, ppq: u64| {
            let timebase = &session.arrangement.timebase;
            let start_tick = 40_003 * ppq / 480;
            let mut conditions = conditions(start_tick, 44_000 * ppq / 480);
            conditions.process_start_tick = timebase
                .seconds_to_ticks(timebase.ticks_to_seconds(start_tick) - 10.0)
                .0;
            only_target(session, &project, &conditions)
        };

        // Act
        let coarse = render_range(&song(480), 480);
        let fine = render_range(&song(4_800), 4_800);

        // Assert
        assert_eq!(coarse.cache_key, fine.cache_key);
        assert_ne!(coarse.range.required.start, fine.range.required.start);
        for (synthesized, required) in [
            (coarse.range.synthesized, fine.range.required),
            (fine.range.synthesized, coarse.range.required),
        ] {
            assert!(synthesized.start <= required.start && synthesized.end >= required.end);
        }
    }

    #[test]
    fn selects_only_realtime_vst3_instrument_tracks_without_external_inputs() {
        // Arrange
        let project = TestProject::new();
        save_catalog(
            &project.root,
            vec![catalog_entry(&project.plugin_path, Some(2.0), false)],
        );
        let session = voice_session(&project);
        let select = |session: &CreativeSession| {
            cache_targets(session, &project.root, &conditions(0, 1_920))
                .unwrap()
                .len()
        };

        // Assert
        assert_eq!(select(&session), 1);
        let mut bypassed = session.clone();
        bypassed.arrangement.tracks[0]
            .instrument
            .as_mut()
            .unwrap()
            .bypassed = true;
        assert_eq!(select(&bypassed), 0);
        let mut external = session.clone();
        external.arrangement.tracks[0].external_audio_source_track_ids =
            vec!["track:source".try_into().unwrap()];
        assert_eq!(select(&external), 0);
        let mut audio = session.clone();
        audio.arrangement.tracks[0].kind = TrackKind::Audio;
        assert_eq!(select(&audio), 0);
        save_catalog(
            &project.root,
            vec![catalog_entry(&project.plugin_path, None, false)],
        );
        assert_eq!(select(&session), 0);
    }
}
