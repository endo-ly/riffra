//! Export of one built-in Instrument's performance as a Sonalloy event sequence.

use crate::instrument::InstrumentDefinitions;
use crate::playback::{self, ControlValue, PlaybackOrder, PlayedControl};
use riffra_api::output::EventsExport;
use riffra_api::params::ProjectExportEventsParams;
use riffra_core::{CreativeSession, DomainError, ProjectTimebase, TrackInstrumentSource};
use serde::Serialize;
use std::mem::discriminant;
use std::ops::Range;

const DEFAULT_SAMPLE_RATE: u32 = 48_000;

#[derive(Serialize)]
struct EventSequence<'a> {
    events: Vec<SequencedEvent<'a>>,
}

#[derive(Serialize)]
struct SequencedEvent<'a> {
    absolute_frame: u64,
    #[serde(flatten)]
    event: Event<'a>,
    #[serde(skip)]
    order: PlaybackOrder,
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Event<'a> {
    NoteOn {
        note_id: u64,
        note: u8,
        velocity: u8,
    },
    NoteOff {
        note_id: u64,
    },
    SustainPedal {
        down: bool,
    },
    PitchBend {
        value: f32,
    },
    ModWheel {
        value: f32,
    },
    Aftertouch {
        value: f32,
    },
    ParameterChange {
        parameter: &'a str,
        native_value: f32,
    },
    ParameterRamp {
        parameter: &'a str,
        to_value: f32,
        duration_frames: u64,
    },
}

/// Writes the events the built-in Instrument of one Track plays within `range`, in ticks.
///
/// # Errors
///
/// Returns an error when the file exists, when the Track plays no built-in
/// Instrument, when its definition is unavailable, when the range holds no
/// frame, or when the file cannot be written.
pub fn export(
    session: &CreativeSession,
    range: Range<u64>,
    definitions: &InstrumentDefinitions<'_>,
    params: &ProjectExportEventsParams,
) -> Result<EventsExport, String> {
    if params.path.exists() {
        return Err(format!(
            "events file already exists: {}",
            params.path.display()
        ));
    }
    let arrangement = &session.arrangement;
    let track = arrangement
        .tracks
        .iter()
        .find(|track| track.id == params.track_id)
        .ok_or_else(|| DomainError::UnknownTrack(params.track_id.to_string()).to_string())?;
    let (instrument, definition_json, resource) = track
        .instrument
        .as_ref()
        .filter(|instrument| !instrument.bypassed)
        .and_then(|instrument| match &instrument.source {
            TrackInstrumentSource::Internal {
                definition_json,
                resource,
            } => Some((instrument, definition_json, resource)),
            TrackInstrumentSource::Vst3(_) => None,
        })
        .ok_or_else(|| {
            format!(
                "track '{}' has no built-in instrument to export events for",
                track.id
            )
        })?;
    let definition_path = definitions.path(resource)?;
    let definition = std::fs::read_to_string(&definition_path).map_err(|error| {
        format!(
            "could not read instrument definition {}: {error}",
            definition_path.display()
        )
    })?;
    let parameters = playback::controls_parameters(arrangement, &track.id)
        .then(|| definitions.parameters(resource))
        .transpose()?;
    let clock = Clock {
        timebase: &arrangement.timebase,
        start_tick: range.start,
        sample_rate: params.sample_rate.unwrap_or(DEFAULT_SAMPLE_RATE),
    };
    let frames = clock.frame(range.end);
    if frames == 0 {
        return Err(format!(
            "the range holds no frame at {} Hz",
            clock.sample_rate
        ));
    }

    let playback = playback::expand(arrangement, &track.id, instrument, range.end);
    let controls = playback::controls(arrangement, &track.id, parameters.as_deref(), range.end)?;
    let started = controls.partition_point(|control| control.tick <= range.start);
    let (before, within) = controls.split_at(started);
    let mut events = clock.restored_controls(before);
    events.extend(
        within
            .iter()
            .filter_map(|control| clock.control(control.tick, control.value, control.order)),
    );
    let first = playback
        .notes
        .partition_point(|note| note.start_tick < range.start);
    let (earlier, notes) = playback.notes.split_at(first);
    for note in notes {
        let on = clock.frame(note.start_tick).min(frames - 1);
        events.push(SequencedEvent {
            absolute_frame: on,
            event: Event::NoteOn {
                note_id: note.note_id,
                note: note.midi,
                velocity: note.note.velocity,
            },
            order: note.on_order(),
        });
        events.push(SequencedEvent {
            absolute_frame: clock.frame(note.end_tick).max(on + 1),
            event: Event::NoteOff {
                note_id: note.note_id,
            },
            order: note.off_order(),
        });
    }
    events.sort_by_key(|event| (event.absolute_frame, event.order));
    press_pedals_after_releases(&mut events);

    let tempo_bpm = clock.start_tempo();
    let mut warnings = Vec::new();
    let sounding = earlier
        .iter()
        .filter(|note| note.end_tick > range.start)
        .count();
    if sounding > 0 {
        warnings.push(format!(
            "notes left out because they start before the range and sound into it: {sounding}"
        ));
    }
    if arrangement
        .timebase
        .tempo_changes
        .iter()
        .any(|change| range.contains(&change.tick) && change.bpm != tempo_bpm)
    {
        warnings.push(format!(
            "the range changes tempo; tempo-synced modulation follows {tempo_bpm} BPM only"
        ));
    }
    if definition != *definition_json {
        warnings.push(
            "the Project plays an earlier copy of the definition than the file at definitionPath holds"
                .into(),
        );
    }
    if !track.external_audio_source_track_ids.is_empty() {
        warnings.push(
            "the instrument takes external audio; render its source Tracks and pass them with --audio-input"
                .into(),
        );
    }

    let payload =
        serde_json::to_vec(&EventSequence { events }).map_err(|error| error.to_string())?;
    riffra_host::write_atomic(&params.path, &payload)
        .map_err(|error| format!("could not write events: {error}"))?;
    Ok(EventsExport {
        path: params.path.to_string_lossy().into_owned(),
        definition_path: definition_path.to_string_lossy().into_owned(),
        sample_rate: clock.sample_rate,
        // Sonalloy rejects events at the duration itself, and notes may end exactly there.
        duration_frames: frames + 1,
        tempo_bpm,
        note_count: notes.len(),
        warnings,
    })
}

/// Places ticks on the frames counted from the range start.
///
/// The audio engine rounds every position from the start of the song, so a
/// range keeps the frames its events have there.
struct Clock<'a> {
    timebase: &'a ProjectTimebase,
    start_tick: u64,
    sample_rate: u32,
}

impl Clock<'_> {
    fn frame(&self, tick: u64) -> u64 {
        self.song_frame(tick) - self.song_frame(self.start_tick)
    }

    fn song_frame(&self, tick: u64) -> u64 {
        self.timebase
            .ticks_to_frames_between(0, tick, self.sample_rate)
    }

    fn start_tempo(&self) -> f64 {
        self.timebase
            .tempo_changes
            .iter()
            .rev()
            .find(|change| change.tick <= self.start_tick)
            .expect("validated project timebase")
            .bpm
    }

    /// Converts one control, or `None` when a Sonalloy event sequence cannot express it.
    fn control<'a>(
        &self,
        tick: u64,
        value: ControlValue<'a>,
        order: PlaybackOrder,
    ) -> Option<SequencedEvent<'a>> {
        let absolute_frame = self.frame(tick);
        let event = match value {
            ControlValue::Sustain(down) => Event::SustainPedal { down },
            ControlValue::PitchBend(value) => Event::PitchBend { value },
            ControlValue::ModWheel(value) => Event::ModWheel { value },
            ControlValue::Aftertouch(value) => Event::Aftertouch { value },
            ControlValue::Parameter { id, value } => Event::ParameterChange {
                parameter: id,
                native_value: value,
            },
            ControlValue::ParameterRamp { id, ramp } => Event::ParameterRamp {
                parameter: id,
                to_value: ramp.to,
                duration_frames: (self.frame(ramp.end_tick) - absolute_frame).max(1),
            },
            ControlValue::ControlChange { .. } => return None,
        };
        Some(SequencedEvent {
            absolute_frame,
            event,
            order,
        })
    }

    /// Places the state the controls up to the range start leave behind on frame zero.
    ///
    /// A ramp starts from the value in effect, and a parameter change only
    /// glides toward its value. A ramp already under way is therefore resumed
    /// behind a one-frame ramp that reaches its current value.
    fn restored_controls<'a>(&self, before: &[PlayedControl<'a>]) -> Vec<SequencedEvent<'a>> {
        let mut latest: Vec<&PlayedControl<'a>> = Vec::new();
        for control in before {
            latest.retain(|held| !drives_same_target(held.value, control.value));
            latest.push(control);
        }
        let mut events = Vec::new();
        for control in latest {
            match control.value {
                ControlValue::ParameterRamp { id, ramp } if ramp.end_tick <= self.start_tick => {
                    events.extend(self.control(
                        self.start_tick,
                        ControlValue::Parameter { id, value: ramp.to },
                        control.order,
                    ));
                }
                ControlValue::ParameterRamp { id, ramp } if control.tick < self.start_tick => {
                    let segment = |absolute_frame, to_value, duration_frames| SequencedEvent {
                        absolute_frame,
                        event: Event::ParameterRamp {
                            parameter: id,
                            to_value,
                            duration_frames,
                        },
                        order: control.order,
                    };
                    let current = ramp.value_at(control.tick, self.start_tick, self.timebase);
                    let remaining = self.frame(ramp.end_tick).saturating_sub(1).max(1);
                    events.push(segment(0, current, 1));
                    events.push(segment(1, ramp.to, remaining));
                }
                value => events.extend(self.control(self.start_tick, value, control.order)),
            }
        }
        events
    }
}

/// Moves pedals pressed on the frame of a note-off one frame later.
///
/// Sonalloy applies the pedal before the note-offs of its frame, which would
/// hold the notes the audio engine releases before it presses the pedal.
/// `events` is in the order of the audio engine and stays sorted.
fn press_pedals_after_releases(events: &mut [SequencedEvent<'_>]) {
    let mut released = None;
    let mut deferred = None;
    for event in events.iter_mut() {
        let frame = Some(event.absolute_frame);
        match event.event {
            Event::NoteOff { .. } => released = frame,
            Event::SustainPedal { down } if deferred == frame || (down && released == frame) => {
                deferred = frame;
                event.absolute_frame += 1;
            }
            _ => {}
        }
    }
    events.sort_by_key(|event| (event.absolute_frame, event.order));
}

fn drives_same_target(left: ControlValue<'_>, right: ControlValue<'_>) -> bool {
    use ControlValue::{Parameter, ParameterRamp};
    match (left, right) {
        (
            Parameter { id: left, .. } | ParameterRamp { id: left, .. },
            Parameter { id: right, .. } | ParameterRamp { id: right, .. },
        ) => left == right,
        _ => discriminant(&left) == discriminant(&right),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::score_yaml::import::tests::session_from_score;
    use crate::test_support::{built_in_catalog, self_describing_definitions};
    use riffra_catalog::instrument::BuiltInInstrumentCatalog;
    use riffra_core::TrackInstrument;
    use serde_json::{Value, json};
    use std::path::PathBuf;

    const SCORE: &str = r#"{
        "meta":{"title":"Events","bpm":120,"meter":"4/4","tuning":"12edo","gate":1,"swing":{"subdivision":16,"ratio":"2/3"}},
        "form":[
            {"section":"a","bars":1,"tonic":"C","scale":"ionian"},
            {"section":"b","bars":1,"tonic":"C","scale":"ionian","bpm":60,"meter":"3/4"}
        ],
        "phrases":{"c":["1:1 2:1 .:14"],"e":["3:1"],"g":["5:4"]},
        "sections":{
            "a":{"parts":{"main":{"instrument":"lead","phrase":"c"}},"events":[
                {"kind":"phrase","instrument":"lead","phrase":"e","at":{"bar":1,"offset_quarters":"1/2"}},
                {"kind":"sustain","instrument":"lead","at":{"bar":1,"offset_quarters":"1/2"},"down":true},
                {"kind":"mod_wheel","instrument":"lead","at":{"bar":1,"offset_quarters":"1/2"},"value":0.5},
                {"kind":"pitch_bend","instrument":"lead","at":{"bar":1,"step":9},"value":-0.25},
                {"kind":"parameter_change","instrument":"lead","at":{"bar":1,"step":5},"parameter":"macro.tone","native_value":0.5},
                {"kind":"automation","instrument":"lead","at":{"bar":1,"step":9},"duration_quarters":2,"parameter":"macro.tone","from_value":0.75,"to_value":1}
            ]},
            "b":{"events":[
                {"kind":"phrase","instrument":"lead","phrase":"g","at":{"bar":1,"step":1}},
                {"kind":"sustain","instrument":"lead","at":{"bar":1,"step":5},"down":false}
            ]}
        },
        "instruments":{"lead":{"preset":"TEST-001"}}
    }"#;

    const DEFINITION: &str = r#"{
        "parameters":[{"id":"macro.tone","default":0,"min":0,"max":1,"scale":"linear"}],
        "layers":[{"id":"main","trigger":{"event":"note_on","key_min":0,"key_max":127,"velocity_min":1,"velocity_max":127}}]
    }"#;

    struct Fixture {
        root: PathBuf,
        catalog: BuiltInInstrumentCatalog,
        session: CreativeSession,
    }

    impl Fixture {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!("riffra-events-{}", uuid::Uuid::now_v7()));
            let catalog = built_in_catalog(&root, DEFINITION);
            let session = session_from_score(SCORE, &root.join("song"), &root, &catalog);
            Self {
                root,
                catalog,
                session,
            }
        }

        fn export(&self, name: &str, range: Range<u64>) -> Result<(EventsExport, Value), String> {
            let path = self.root.join(name);
            let export = export(
                &self.session,
                range,
                &self_describing_definitions(&self.catalog, &self.root),
                &ProjectExportEventsParams {
                    path: path.clone(),
                    track_id: self.session.arrangement.tracks[0].id.clone(),
                    range: Default::default(),
                    sample_rate: None,
                },
            )?;
            let mut document: Value =
                serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
            Ok((export, document["events"].take()))
        }

        fn quarters(&self, quarters: u64) -> u64 {
            quarters * u64::from(self.session.arrangement.timebase.ppq)
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn whole_song_follows_swing_tempo_and_the_engine_order() {
        // Arrange
        let fixture = Fixture::new();

        // Act
        let (export, events) = fixture.export("whole", 0..fixture.quarters(7)).unwrap();

        // Assert
        assert_eq!(
            events,
            json!([
                {"absolute_frame": 0, "type": "note_on", "note_id": 0, "note": 60, "velocity": 100},
                {"absolute_frame": 8000, "type": "note_off", "note_id": 0},
                {"absolute_frame": 8000, "type": "note_on", "note_id": 1, "note": 62, "velocity": 100},
                {"absolute_frame": 12000, "type": "note_off", "note_id": 1},
                {"absolute_frame": 12000, "type": "mod_wheel", "value": 0.5},
                {"absolute_frame": 12000, "type": "note_on", "note_id": 2, "note": 64, "velocity": 100},
                {"absolute_frame": 12001, "type": "sustain_pedal", "down": true},
                {"absolute_frame": 18000, "type": "note_off", "note_id": 2},
                {"absolute_frame": 24000, "type": "parameter_change", "parameter": "macro.tone", "native_value": 0.5},
                {"absolute_frame": 48000, "type": "pitch_bend", "value": -0.25},
                {"absolute_frame": 48000, "type": "parameter_ramp", "parameter": "macro.tone", "to_value": 1.0, "duration_frames": 48000},
                {"absolute_frame": 96000, "type": "note_on", "note_id": 3, "note": 67, "velocity": 100},
                {"absolute_frame": 144000, "type": "note_off", "note_id": 3},
                {"absolute_frame": 144000, "type": "sustain_pedal", "down": false},
            ])
        );
        assert_eq!(export.duration_frames, 240_001);
        assert_eq!(export.note_count, 4);
        assert_eq!(
            export.warnings,
            ["the range changes tempo; tempo-synced modulation follows 120 BPM only"]
        );
        assert_eq!(
            std::fs::read_to_string(export.definition_path).unwrap(),
            DEFINITION
        );
        assert_eq!(
            fixture.export("whole", 0..1).unwrap_err(),
            format!(
                "events file already exists: {}",
                fixture.root.join("whole").display()
            )
        );
    }

    #[test]
    fn a_partial_range_restores_the_controls_in_effect_and_cuts_ramps_at_both_ends() {
        // Arrange
        let fixture = Fixture::new();
        let ppq = fixture.quarters(1);

        // Act
        let (_, inside_ramp) = fixture.export("ramp", 3 * ppq..3 * ppq + ppq / 2).unwrap();
        let (held, after_ramp) = fixture.export("held", 5 * ppq..7 * ppq).unwrap();

        // Assert
        assert_eq!(
            inside_ramp,
            json!([
                {"absolute_frame": 0, "type": "sustain_pedal", "down": true},
                {"absolute_frame": 0, "type": "mod_wheel", "value": 0.5},
                {"absolute_frame": 0, "type": "pitch_bend", "value": -0.25},
                {"absolute_frame": 0, "type": "parameter_ramp", "parameter": "macro.tone", "to_value": 0.75, "duration_frames": 1},
                {"absolute_frame": 1, "type": "parameter_ramp", "parameter": "macro.tone", "to_value": 0.875, "duration_frames": 11999},
            ])
        );
        assert_eq!(
            after_ramp,
            json!([
                {"absolute_frame": 0, "type": "mod_wheel", "value": 0.5},
                {"absolute_frame": 0, "type": "pitch_bend", "value": -0.25},
                {"absolute_frame": 0, "type": "parameter_change", "parameter": "macro.tone", "native_value": 1.0},
                {"absolute_frame": 0, "type": "sustain_pedal", "down": false},
            ])
        );
        assert_eq!(held.tempo_bpm, 60.0);
        assert!(held.warnings.is_empty());
    }

    #[test]
    fn a_partial_range_keeps_the_frames_of_the_whole_song() {
        // Arrange: no beat of this tempo starts on a whole frame.
        let mut fixture = Fixture::new();
        let timebase = &mut fixture.session.arrangement.timebase;
        for change in &mut timebase.tempo_changes {
            change.bpm = 133.0;
        }
        let start = fixture.quarters(1) / 4;
        let end = fixture.quarters(7);
        let start_frame = fixture
            .session
            .arrangement
            .timebase
            .ticks_to_frames_between(0, start, DEFAULT_SAMPLE_RATE);
        let note_frames = |events: &Value, offset: u64| {
            events
                .as_array()
                .unwrap()
                .iter()
                .filter(|event| event["type"] == "note_on" && event["note_id"] != 0)
                .map(|event| event["absolute_frame"].as_u64().unwrap() + offset)
                .collect::<Vec<_>>()
        };

        // Act
        let (_, whole) = fixture.export("whole", 0..end).unwrap();
        let (_, partial) = fixture.export("partial", start..end).unwrap();

        // Assert
        assert_eq!(note_frames(&partial, start_frame), note_frames(&whole, 0));
    }

    #[test]
    fn differences_from_the_project_are_reported() {
        // Arrange
        let mut fixture = Fixture::new();
        let source = fixture.session.arrangement.tracks[0].id.clone();
        let track = &mut fixture.session.arrangement.tracks[0];
        track.external_audio_source_track_ids = vec![source];
        let TrackInstrumentSource::Internal {
            definition_json, ..
        } = &mut track.instrument.as_mut().unwrap().source
        else {
            panic!("the Score plays a built-in instrument");
        };
        definition_json.push('\n');
        let quarter = fixture.quarters(1);

        // Act
        let (export, _) = fixture
            .export("held", 4 * quarter + quarter / 2..7 * quarter)
            .unwrap();

        // Assert
        assert_eq!(export.note_count, 0);
        assert_eq!(
            export.warnings,
            [
                "notes left out because they start before the range and sound into it: 1",
                "the Project plays an earlier copy of the definition than the file at definitionPath holds",
                "the instrument takes external audio; render its source Tracks and pass them with --audio-input",
            ]
        );
    }

    #[test]
    fn tracks_without_a_playing_built_in_instrument_are_rejected() {
        // Arrange
        let mut fixture = Fixture::new();
        let track = &mut fixture.session.arrangement.tracks[0];
        let expected = format!(
            "track '{}' has no built-in instrument to export events for",
            track.id
        );
        track.instrument.as_mut().unwrap().bypassed = true;

        // Act
        let bypassed = fixture.export("bypassed", 0..1).unwrap_err();
        fixture.session.arrangement.tracks[0].instrument = Some(
            TrackInstrument::vst3(
                "device:vst3".try_into().unwrap(),
                "Plugin".into(),
                "plugin.vst3".into(),
            )
            .unwrap(),
        );
        let vst3 = fixture.export("vst3", 0..1).unwrap_err();

        // Assert
        assert_eq!(bypassed, expected);
        assert_eq!(vst3, expected);
    }
}
