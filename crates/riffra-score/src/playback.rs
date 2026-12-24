//! Expansion of one Track's Clips into the performance its Instrument plays.

use crate::instrument::{Parameter, Parameters, Scale};
use riffra_core::{
    Arrangement, InstrumentControlEventKind, MidiClip, MidiEvent, MidiEventKind, MidiNote,
    ProjectTimebase, TrackId, TrackInstrument,
};
use std::collections::HashMap;

const MOD_WHEEL_CONTROLLER: u8 = 1;
const SUSTAIN_CONTROLLER: u8 = 64;

/// The Clips one Track plays and their notes, in absolute ticks from the start of the song.
pub(crate) struct Playback<'a> {
    pub(crate) passes: Vec<ClipPass<'a>>,
    /// Ordered by start.
    pub(crate) notes: Vec<PlayedNote<'a>>,
}

/// One run through a Clip; a looping Clip has several.
pub(crate) struct ClipPass<'a> {
    pub(crate) clip: &'a MidiClip,
    pub(crate) start_tick: u64,
    pub(crate) end_tick: u64,
    first_note_id: u64,
    clip_order: usize,
    iteration: usize,
}

pub(crate) struct PlayedNote<'a> {
    /// Identifier the audio engine gives the note. Instruments seed the note's
    /// random phases and noise with it.
    pub(crate) note_id: u64,
    pub(crate) start_tick: u64,
    pub(crate) end_tick: u64,
    /// The note the Instrument receives.
    pub(crate) midi: u8,
    pub(crate) note: &'a MidiNote,
    clip_order: usize,
    iteration: usize,
}

pub(crate) struct PlayedControl<'a> {
    pub(crate) tick: u64,
    pub(crate) channel: u8,
    pub(crate) order: PlaybackOrder,
    pub(crate) value: ControlValue<'a>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum ControlValue<'a> {
    Sustain(bool),
    PitchBend(f32),
    ModWheel(f32),
    Aftertouch(f32),
    Parameter { id: &'a str, value: f32 },
    ParameterRamp { id: &'a str, ramp: Ramp },
    ControlChange { number: u8, value: u8 },
}

/// A parameter movement from the value in effect when it starts.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Ramp {
    pub(crate) from: f32,
    pub(crate) to: f32,
    pub(crate) end_tick: u64,
    pub(crate) scale: Scale,
}

/// Position of an event among the others of its Track, as the audio engine resolves ties.
#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) struct PlaybackOrder {
    tick: u64,
    category: EventCategory,
    clip_order: usize,
    iteration: usize,
    source_order: u32,
}

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
enum EventCategory {
    NoteOff,
    SustainPedal,
    Control,
    NoteOn,
}

impl PlayedNote<'_> {
    pub(crate) fn on_order(&self) -> PlaybackOrder {
        self.order(self.start_tick, EventCategory::NoteOn)
    }

    pub(crate) fn off_order(&self) -> PlaybackOrder {
        self.order(self.end_tick, EventCategory::NoteOff)
    }

    fn order(&self, tick: u64, category: EventCategory) -> PlaybackOrder {
        PlaybackOrder {
            tick,
            category,
            clip_order: self.clip_order,
            iteration: self.iteration,
            source_order: 0,
        }
    }
}

/// Expands every Clip of `track` that sounds before `end_tick` into its notes.
pub(crate) fn expand<'a>(
    arrangement: &'a Arrangement,
    track: &TrackId,
    instrument: &TrackInstrument,
    end_tick: u64,
) -> Playback<'a> {
    let passes = passes(arrangement, track, end_tick);
    let mut notes = passes
        .iter()
        .flat_map(|pass| notes(pass, instrument, end_tick))
        .collect::<Vec<_>>();
    notes.sort_by_key(PlayedNote::on_order);
    Playback { passes, notes }
}

/// Whether a Clip `track` plays controls an Instrument parameter.
pub(crate) fn controls_parameters(arrangement: &Arrangement, track: &TrackId) -> bool {
    playing_clips(arrangement, track)
        .flat_map(|clip| &clip.instrument_control_events)
        .any(|event| {
            matches!(
                event.kind,
                InstrumentControlEventKind::ParameterChange { .. }
                    | InstrumentControlEventKind::ParameterRamp { .. }
            )
        })
}

/// Expands the controls `track` receives up to `end_tick`, in the order the audio engine applies them.
///
/// Key switches select an articulation instead of a value and are left out.
/// `parameters` belongs to the Instrument the Track plays; without it, parameter
/// controls are left out too.
///
/// # Errors
///
/// Returns an error when the Instrument has no parameter a control names.
pub(crate) fn controls<'a>(
    arrangement: &'a Arrangement,
    track: &TrackId,
    parameters: Option<&Parameters>,
    end_tick: u64,
) -> Result<Vec<PlayedControl<'a>>, String> {
    let passes = passes(arrangement, track, end_tick);
    let mut sources = passes.iter().flat_map(sources).collect::<Vec<_>>();
    sources.sort_by_key(|(order, _)| *order);

    let mut latest: HashMap<&str, (u64, Motion)> = HashMap::new();
    let mut controls = Vec::new();
    for (order, source) in sources {
        let (channel, value) = match source {
            Source::Raw(event) => (event.channel, raw_value(event)),
            Source::Native(kind) => {
                let value = match kind {
                    InstrumentControlEventKind::SustainPedal { down } => {
                        ControlValue::Sustain(*down)
                    }
                    InstrumentControlEventKind::PitchBend { value } => {
                        ControlValue::PitchBend(*value)
                    }
                    InstrumentControlEventKind::ModWheel { value } => {
                        ControlValue::ModWheel(*value)
                    }
                    InstrumentControlEventKind::Aftertouch { value } => {
                        ControlValue::Aftertouch(*value)
                    }
                    InstrumentControlEventKind::ControlChange { number, value } => {
                        controller_value(*number, *value)
                    }
                    InstrumentControlEventKind::KeySwitch { .. } => continue,
                    InstrumentControlEventKind::ParameterChange {
                        parameter,
                        native_value,
                    } => {
                        let Some(parameters) = parameters else {
                            continue;
                        };
                        parameters.get(parameter)?;
                        latest.insert(parameter, (order.tick, Motion::Hold(*native_value)));
                        ControlValue::Parameter {
                            id: parameter,
                            value: *native_value,
                        }
                    }
                    InstrumentControlEventKind::ParameterRamp {
                        parameter,
                        to_value,
                        duration_ticks,
                        ..
                    } => {
                        let Some(parameters) = parameters else {
                            continue;
                        };
                        let Parameter { default, scale } = parameters.get(parameter)?;
                        let ramp = Ramp {
                            from: latest.get(parameter.as_str()).map_or(
                                default,
                                |(tick, motion)| {
                                    motion.value_at(*tick, order.tick, &arrangement.timebase)
                                },
                            ),
                            to: *to_value,
                            end_tick: order.tick + duration_ticks,
                            scale,
                        };
                        latest.insert(parameter, (order.tick, Motion::Ramp(ramp)));
                        let Some(ramp) = ramp.until(order.tick, end_tick, &arrangement.timebase)
                        else {
                            continue;
                        };
                        ControlValue::ParameterRamp {
                            id: parameter,
                            ramp,
                        }
                    }
                };
                (1, value)
            }
        };
        controls.push(PlayedControl {
            tick: order.tick,
            channel,
            order,
            value,
        });
    }
    Ok(controls)
}

/// What a control makes its target do from its tick on.
#[derive(Clone, Copy)]
pub(crate) enum Motion {
    Hold(f32),
    Ramp(Ramp),
}

impl Motion {
    /// Returns the value a motion started at `start_tick` has reached at `tick`.
    pub(crate) fn value_at(&self, start_tick: u64, tick: u64, timebase: &ProjectTimebase) -> f32 {
        match self {
            Self::Hold(value) => *value,
            Self::Ramp(ramp) => ramp.value_at(start_tick, tick, timebase),
        }
    }
}

impl Ramp {
    /// Returns the value a ramp started at `start_tick` has reached at `tick`.
    ///
    /// The Instrument moves by elapsed time, so a tempo change bends the ramp in ticks.
    pub(crate) fn value_at(&self, start_tick: u64, tick: u64, timebase: &ProjectTimebase) -> f32 {
        if tick >= self.end_tick {
            return self.to;
        }
        let start = timebase.ticks_to_seconds(start_tick);
        let progress = (timebase.ticks_to_seconds(tick) - start)
            / (timebase.ticks_to_seconds(self.end_tick) - start);
        let (from, to) = (f64::from(self.from), f64::from(self.to));
        (match self.scale {
            Scale::Linear => from + (to - from) * progress,
            Scale::Log2 => from * (to / from).powf(progress),
        }) as f32
    }

    /// Cuts the ramp at `end_tick`, or returns `None` when nothing of it remains.
    fn until(self, start_tick: u64, end_tick: u64, timebase: &ProjectTimebase) -> Option<Self> {
        if end_tick >= self.end_tick {
            return Some(self);
        }
        (end_tick > start_tick).then(|| Self {
            to: self.value_at(start_tick, end_tick, timebase),
            end_tick,
            ..self
        })
    }
}

fn playing_clips<'a>(
    arrangement: &'a Arrangement,
    track: &TrackId,
) -> impl Iterator<Item = &'a MidiClip> {
    arrangement
        .midi_clips
        .iter()
        .filter(move |clip| clip.track_id == *track && !clip.muted)
}

fn passes<'a>(arrangement: &'a Arrangement, track: &TrackId, end_tick: u64) -> Vec<ClipPass<'a>> {
    let clips = arrangement
        .midi_clips
        .iter()
        .filter(|clip| clip.track_id == *track)
        .collect::<Vec<_>>();
    let notes_per_iteration = clips
        .iter()
        .map(|clip| clip.notes.len() as u64)
        .sum::<u64>();
    let mut passes = Vec::new();
    let mut next_note_id = 0;
    for (clip_order, clip) in clips.into_iter().enumerate() {
        let mut first_note_id = next_note_id;
        next_note_id += clip.notes.len() as u64;
        if clip.muted {
            continue;
        }
        let mut start = clip.start_tick.0;
        let mut iteration = 0;
        while start < end_tick {
            let end = start.saturating_add(clip.duration_ticks);
            passes.push(ClipPass {
                clip,
                start_tick: start,
                end_tick: end.min(end_tick),
                first_note_id,
                clip_order,
                iteration,
            });
            if !clip.loop_enabled {
                break;
            }
            start = end;
            first_note_id += notes_per_iteration;
            iteration += 1;
        }
    }
    passes
}

fn notes<'a>(
    pass: &ClipPass<'a>,
    instrument: &TrackInstrument,
    end_tick: u64,
) -> Vec<PlayedNote<'a>> {
    let mut notes = Vec::new();
    for (note_id, note) in (pass.first_note_id..).zip(&pass.clip.notes) {
        let start_tick = pass.start_tick.saturating_add(note.start_tick.0);
        if start_tick >= end_tick {
            continue;
        }
        let Some(midi) = instrument.midi.output_note(note.note) else {
            continue;
        };
        if instrument
            .midi
            .keyswitches
            .iter()
            .any(|keyswitch| keyswitch.note == midi)
        {
            continue;
        }
        notes.push(PlayedNote {
            note_id,
            start_tick,
            end_tick: start_tick
                .saturating_add(note.duration_ticks)
                .min(pass.end_tick),
            midi,
            note,
            clip_order: pass.clip_order,
            iteration: pass.iteration,
        });
    }
    notes
}

enum Source<'a> {
    Raw(&'a MidiEvent),
    Native(&'a InstrumentControlEventKind),
}

impl Source<'_> {
    fn category(&self) -> EventCategory {
        let sustain = match self {
            Self::Raw(event) => {
                event.kind == MidiEventKind::ControlChange && event.data1 == SUSTAIN_CONTROLLER
            }
            Self::Native(kind) => matches!(
                kind,
                InstrumentControlEventKind::SustainPedal { .. }
                    | InstrumentControlEventKind::ControlChange {
                        number: SUSTAIN_CONTROLLER,
                        ..
                    }
            ),
        };
        if sustain {
            EventCategory::SustainPedal
        } else {
            EventCategory::Control
        }
    }
}

fn sources<'a>(pass: &ClipPass<'a>) -> Vec<(PlaybackOrder, Source<'a>)> {
    let raw = pass
        .clip
        .events
        .iter()
        .map(|event| (event.tick.0, 0, Source::Raw(event)));
    let native = pass.clip.instrument_control_events.iter().map(|event| {
        (
            event.tick.0,
            event.source_order,
            Source::Native(&event.kind),
        )
    });
    raw.chain(native)
        .map(|(tick, source_order, source)| {
            let order = PlaybackOrder {
                tick: pass.start_tick.saturating_add(tick),
                category: source.category(),
                clip_order: pass.clip_order,
                iteration: pass.iteration,
                source_order,
            };
            (order, source)
        })
        .filter(|(order, _)| order.tick <= pass.end_tick)
        .collect()
}

/// Reads one raw MIDI event with the audio engine's conversion.
fn raw_value(event: &MidiEvent) -> ControlValue<'static> {
    match event.kind {
        MidiEventKind::ControlChange => controller_value(event.data1, event.data2),
        MidiEventKind::PitchBend => {
            let value = i16::from(event.data1) | (i16::from(event.data2) << 7);
            ControlValue::PitchBend(f32::from(value - 8192) / 8192.0)
        }
        MidiEventKind::ChannelPressure => ControlValue::Aftertouch(f32::from(event.data1) / 127.0),
    }
}

fn controller_value(number: u8, value: u8) -> ControlValue<'static> {
    match number {
        MOD_WHEEL_CONTROLLER => ControlValue::ModWheel(f32::from(value) / 127.0),
        SUSTAIN_CONTROLLER => ControlValue::Sustain(value >= 64),
        _ => ControlValue::ControlChange { number, value },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use riffra_core::{InstrumentControlEvent, TimelineTick};

    fn raw(kind: MidiEventKind, tick: u64, data1: u8, data2: u8) -> MidiEvent {
        MidiEvent {
            id: format!("{kind:?}:{tick}:{data1}"),
            kind,
            tick: TimelineTick(tick),
            channel: 2,
            data1,
            data2,
        }
    }

    fn native(
        tick: u64,
        source_order: u32,
        kind: InstrumentControlEventKind,
    ) -> InstrumentControlEvent {
        InstrumentControlEvent {
            id: format!("native:{source_order}"),
            tick: TimelineTick(tick),
            source_order,
            kind,
        }
    }

    fn clip(id: &str, start_tick: u64) -> MidiClip {
        MidiClip {
            id: id.try_into().unwrap(),
            name: id.into(),
            track_id: "keys".try_into().unwrap(),
            asset_id: None,
            start_tick: TimelineTick(start_tick),
            duration_ticks: 960,
            notes: Vec::new(),
            events: Vec::new(),
            instrument_control_events: Vec::new(),
            muted: false,
            loop_enabled: false,
            recording_take_id: None,
        }
    }

    fn note(note: u8, start_tick: u64) -> MidiNote {
        MidiNote {
            id: format!("note:{note}"),
            note,
            start_tick: TimelineTick(start_tick),
            duration_ticks: 240,
            velocity: 100,
            channel: 1,
            lyric: None,
        }
    }

    #[test]
    fn note_ids_count_every_clip_and_loop_pass_like_the_engine() {
        // Arrange: the engine numbers the notes of muted Clips and of silent notes too.
        let mut muted = clip("muted", 0);
        muted.notes = vec![note(60, 0), note(61, 240)];
        muted.muted = true;
        let mut looping = clip("looping", 0);
        looping.notes = vec![note(62, 480), note(127, 0), note(63, 0)];
        looping.loop_enabled = true;
        let mut later = clip("later", 960);
        later.notes = vec![note(64, 0)];
        let mut instrument = TrackInstrument::built_in(
            "device:keys".try_into().unwrap(),
            "Keys".into(),
            "01-keys".into(),
            "{}".into(),
        )
        .unwrap();
        instrument.midi.transpose_semitones = 1;
        let arrangement = Arrangement {
            midi_clips: vec![muted, looping, later],
            ..Default::default()
        };

        // Act
        let playback = expand(
            &arrangement,
            &"keys".try_into().unwrap(),
            &instrument,
            1_920,
        );

        // Assert
        assert_eq!(
            playback
                .notes
                .iter()
                .map(|note| (note.start_tick, note.midi, note.note_id))
                .collect::<Vec<_>>(),
            [
                (0, 64, 4),
                (480, 63, 2),
                (960, 64, 10),
                (960, 65, 5),
                (1_440, 63, 8),
            ]
        );
    }

    fn played_controls(clips: Vec<MidiClip>, end_tick: u64) -> Vec<(u64, u8, String)> {
        let arrangement = Arrangement {
            midi_clips: clips,
            ..Default::default()
        };
        controls(&arrangement, &"keys".try_into().unwrap(), None, end_tick)
            .unwrap()
            .iter()
            .map(|control| {
                (
                    control.tick,
                    control.channel,
                    format!("{:?}", control.value),
                )
            })
            .collect()
    }

    #[test]
    fn controllers_become_the_values_the_engine_plays() {
        // Arrange
        let mut clip = clip("clip", 0);
        clip.events = vec![
            raw(MidiEventKind::ControlChange, 0, 64, 63),
            raw(MidiEventKind::ControlChange, 10, 64, 64),
            raw(MidiEventKind::ControlChange, 20, 1, 127),
            raw(MidiEventKind::ControlChange, 30, 11, 90),
            raw(MidiEventKind::PitchBend, 40, 0, 0),
            raw(MidiEventKind::PitchBend, 50, 0, 96),
            raw(MidiEventKind::ChannelPressure, 60, 127, 0),
        ];
        clip.instrument_control_events = vec![
            native(
                70,
                0,
                InstrumentControlEventKind::ControlChange {
                    number: 1,
                    value: 0,
                },
            ),
            native(
                80,
                1,
                InstrumentControlEventKind::ControlChange {
                    number: 64,
                    value: 127,
                },
            ),
        ];

        // Act
        let controls = played_controls(vec![clip], 960);

        // Assert
        assert_eq!(
            controls,
            [
                (0, 2, "Sustain(false)".to_owned()),
                (10, 2, "Sustain(true)".into()),
                (20, 2, "ModWheel(1.0)".into()),
                (30, 2, "ControlChange { number: 11, value: 90 }".into()),
                (40, 2, "PitchBend(-1.0)".into()),
                (50, 2, "PitchBend(0.5)".into()),
                (60, 2, "Aftertouch(1.0)".into()),
                (70, 1, "ModWheel(0.0)".into()),
                (80, 1, "Sustain(true)".into()),
            ]
        );
    }

    #[test]
    fn simultaneous_controls_follow_category_clip_pass_and_source_order() {
        // Arrange
        let wheel = |value| InstrumentControlEventKind::ModWheel { value };
        let mut looping = clip("looping", 0);
        looping.loop_enabled = true;
        looping.instrument_control_events = vec![
            native(960, 3, wheel(0.3)),
            native(0, 2, wheel(0.2)),
            native(0, 1, wheel(0.1)),
        ];
        let mut later = clip("later", 960);
        later.instrument_control_events = vec![
            native(0, 0, wheel(0.9)),
            native(
                0,
                1,
                InstrumentControlEventKind::SustainPedal { down: true },
            ),
        ];

        // Act
        let controls = played_controls(vec![looping, later], 1_000);

        // Assert
        assert_eq!(
            controls
                .into_iter()
                .filter(|(tick, ..)| *tick == 960)
                .map(|(_, _, value)| value)
                .collect::<Vec<_>>(),
            [
                "Sustain(true)",
                "ModWheel(0.3)",
                "ModWheel(0.1)",
                "ModWheel(0.2)",
                "ModWheel(0.9)",
            ]
        );
    }
}
