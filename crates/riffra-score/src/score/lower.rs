use num_traits::ToPrimitive;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

use riffra_core::KeySwitchMode;

use super::production::ArticulationControl;

use super::time::{Quarter, ppq, rational, tick};
use super::{
    Error, MeterChange, MusicalEvent, Occurrence, PerformanceControl, PerformanceControlKind,
    PerformanceEvents, Result, ScoreLane, ScorePlan, TempoChange, array, integer, number, object,
    optional_int, optional_number, q, required, string, text_field,
};
use super::{resolve, syntax};

/// Articulation definitions and kit relationships needed by performance controls.
pub(crate) struct ControlSources {
    pub(crate) articulations: BTreeMap<String, BTreeMap<String, ArticulationControl>>,
    pub(crate) articulation_paths: BTreeMap<String, String>,
    pub(crate) kits: BTreeSet<String>,
    pub(crate) members: BTreeMap<String, String>,
    pub(crate) audio: BTreeSet<String>,
}

#[derive(Clone)]
struct Section {
    name: String,
    occurrence: usize,
    value: Value,
    start: Quarter,
    length: Quarter,
    bars: Vec<Quarter>,
    meter: (u8, u8),
    tonic: i32,
    scale: Option<String>,
    tonic_name: String,
    swing: Option<super::time::Swing>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ControlTargetRequirement {
    Common,
    BuiltInOnly,
    Vst3OrKit,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PerformanceTarget {
    PitchBend,
    ModWheel,
    Aftertouch,
}

impl PerformanceTarget {
    fn event(self, value: f32) -> MusicalEvent {
        match self {
            Self::PitchBend => MusicalEvent::PitchBend { tick: 0, value },
            Self::ModWheel => MusicalEvent::ModWheel { tick: 0, value },
            Self::Aftertouch => MusicalEvent::Aftertouch { tick: 0, value },
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
enum Target {
    Performance(PerformanceTarget),
    Cc(u8),
    Parameter(String),
}

impl Target {
    fn parse(name: &str) -> Self {
        match name {
            "pitch_bend" => Self::Performance(PerformanceTarget::PitchBend),
            "mod_wheel" => Self::Performance(PerformanceTarget::ModWheel),
            "aftertouch" => Self::Performance(PerformanceTarget::Aftertouch),
            _ => match name.strip_prefix("cc:") {
                Some(_) => Self::Cc(super::cc_number(name).expect("validated cc target")),
                None => Self::Parameter(name.to_owned()),
            },
        }
    }

    fn requirement(&self) -> ControlTargetRequirement {
        match self {
            Self::Cc(_) => ControlTargetRequirement::Vst3OrKit,
            Self::Parameter(_) => ControlTargetRequirement::BuiltInOnly,
            Self::Performance(_) => ControlTargetRequirement::Common,
        }
    }

    fn value(&self, value: &Value, path: &str) -> Result<f32> {
        match self {
            Self::Cc(_) => {
                let number = value
                    .as_i64()
                    .and_then(|number| u8::try_from(number).ok())
                    .filter(|number| *number <= 127)
                    .ok_or_else(|| Error::new(path, "cc value must be an integer 0..127"))?;
                Ok(f32::from(number))
            }
            Self::Parameter(_) => number(value, path)?
                .to_f32()
                .filter(|value| value.is_finite())
                .ok_or_else(|| Error::new(path, "parameter value must be finite")),
            Self::Performance(target) => {
                let number = number(value, path)?;
                let min = if matches!(target, PerformanceTarget::PitchBend) {
                    -1.0
                } else {
                    0.0
                };
                if !(min..=1.0).contains(&number) {
                    return Err(Error::new(
                        path,
                        "control value is outside its allowed range",
                    ));
                }
                number
                    .to_f32()
                    .filter(|value| value.is_finite())
                    .ok_or_else(|| Error::new(path, "control value is outside its allowed range"))
            }
        }
    }
}

#[derive(Clone)]
enum EventKind {
    Ready(MusicalEvent),
    Ramp(PerformanceTarget, f32, f32),
}

#[derive(Clone, Default)]
struct SourceToken {
    spelling: Option<String>,
    token_offset: Option<usize>,
}

#[derive(Clone)]
struct Event {
    id: String,
    at: Quarter,
    duration: Quarter,
    kind: EventKind,
    source: String,
    trigger: bool,
    token: SourceToken,
    source_bar: Option<usize>,
    velocity: i64,
}

#[derive(Clone, Default)]
struct ControlPosition {
    section: String,
    occurrence: usize,
    bar: usize,
    step: String,
}

impl ControlPosition {
    fn at(section: &Section, at: &Quarter) -> Self {
        let (bar, step) = section_bar_step(section, &(at - &section.start));
        Self {
            section: section.name.clone(),
            occurrence: section.occurrence,
            bar,
            step,
        }
    }
}

struct ArticulationInterval {
    source: String,
    name: String,
    start: Quarter,
    end: Quarter,
    path: String,
    position: ControlPosition,
}

struct MidiControllerEvent {
    source: String,
    number: u8,
    from: u8,
    to: u8,
    at: Quarter,
    duration: Quarter,
    path: String,
    position: ControlPosition,
    token: SourceToken,
}

struct MidiInterval<'a> {
    source: String,
    number: u8,
    start: &'a Quarter,
    end: Quarter,
    path: &'a str,
    token: &'a SourceToken,
    position: Option<&'a ControlPosition>,
}

struct Motion {
    target: Target,
    at: Quarter,
    duration: Quarter,
    from: f32,
    to: Option<f32>,
    path: String,
    token: SourceToken,
}

struct Builder<'a> {
    doc: &'a Value,
    controls: &'a ControlSources,
    events: Vec<Event>,
    articulation_intervals: Vec<ArticulationInterval>,
    midi_controllers: Vec<MidiControllerEvent>,
    harmony: Vec<(Quarter, Option<syntax::Chord>, i32, Quarter)>,
    gate: Quarter,
    octave: i32,
    transforms: Vec<(Quarter, Value, String)>,
    dynamics: Vec<(String, Quarter, Quarter, i64, i64, String)>,
    warnings: Vec<super::ScoreWarning>,
    pedal_instruments: BTreeSet<String>,
}

pub(super) fn lower(
    doc: &Value,
    controls: &ControlSources,
    additional_times: &[Quarter],
) -> Result<ScorePlan> {
    let meta = &doc["meta"];
    let bpm = number(required(meta, "bpm", "meta")?, "meta.bpm")?;
    if bpm <= 0.0 {
        return Err(Error::new("meta.bpm", "expected positive BPM"));
    }
    let meter =
        syntax::meter(text_field(meta, "meter", "meta")?).map_err(|e| e.at("meta.meter"))?;
    let gate = meta
        .get("gate")
        .map_or(Ok(q(1, 1)), |v| rational(v, "meta.gate"))?;
    if gate <= q(0, 1) || gate > q(1, 1) {
        return Err(Error::new(
            "meta.gate",
            "gate must be greater than zero and at most one",
        ));
    }
    let octave = i32::try_from(optional_int(meta, "reference_octave", 4, "meta")?)
        .map_err(|_| Error::new("meta.reference_octave", "octave is out of range"))?;
    if !(-1..=9).contains(&octave) {
        return Err(Error::new("meta.reference_octave", "octave must be -1..9"));
    }
    let (sections, start, mut tempos, meters) = resolve_form(doc, bpm, meter)?;
    expand_tempos(doc, &sections, &mut tempos, &start)?;
    let mut builder = Builder {
        doc,
        controls,
        events: Vec::new(),
        articulation_intervals: Vec::new(),
        midi_controllers: Vec::new(),
        harmony: Vec::new(),
        gate,
        octave,
        transforms: Vec::new(),
        dynamics: Vec::new(),
        warnings: Vec::new(),
        pedal_instruments: BTreeSet::new(),
    };
    expand_declared_events(doc, &mut builder)?;
    for section in &sections {
        builder.chords(section)?;
    }
    builder.harmony.sort_by(|a, b| a.3.cmp(&b.3));
    for (index, change) in builder.harmony.iter().enumerate() {
        if change.0 < q(0, 1) || (index > 0 && change.0 <= builder.harmony[index - 1].0) {
            return Err(Error::new(
                "sections",
                "chord anticipation must follow previous chord change and remain within score",
            ));
        }
    }
    builder.harmony.sort_by(|a, b| a.0.cmp(&b.0));
    for section in &sections {
        builder.section(section)?;
    }
    for (start, value, path) in std::mem::take(&mut builder.transforms) {
        let section = sections
            .iter()
            .find(|s| s.start == start)
            .expect("resolved occurrence");
        builder.transform(section, &value, &path)?;
    }
    builder.apply_dynamics()?;
    builder.offset_timing(&start)?;
    builder.validate_controls()?;
    let timeline = compile_timeline(
        meta,
        &builder,
        &sections,
        &start,
        &tempos,
        &meters,
        additional_times,
    )?;
    let performance_controls = builder.resolve_performance_controls(&start, &timeline)?;
    let warnings = std::mem::take(&mut builder.warnings);
    let lanes = compile_lanes(&builder.events, &timeline, &start, doc, controls)?;
    let occurrences = inspect_sections(&sections, &builder.harmony, &timeline)?;
    Ok(ScorePlan {
        source: super::Source::default(),
        title: text_field(meta, "title", "meta")?.into(),
        instruments: object(&doc["instruments"], "instruments")?.clone(),
        production_sources: BTreeMap::new(),
        production_effects: BTreeMap::new(),
        kits: BTreeMap::new(),
        kit_members: BTreeMap::new(),
        audio_instruments: BTreeSet::new(),
        audio_clips: BTreeMap::new(),
        mix: None,
        lanes,
        performance_controls,
        sections: occurrences,
        length_ticks: timeline.length_ticks,
        ticks_per_beat: timeline.ticks_per_beat,
        master: meta.get("master").cloned(),
        fade_out_seconds: optional_number(meta, "fade_out_seconds", 0.0, "meta")?,
        timeline,
        warnings,
    })
}

fn expand_declared_events(doc: &Value, builder: &mut Builder<'_>) -> Result<()> {
    for (name, _) in object(&doc["sections"], "sections")? {
        let section = resolve::inherit(
            &doc["sections"],
            name,
            false,
            &format!("sections.{name}"),
            doc.get("drums"),
        )?;
        if let Some(events) = section.get("events") {
            for (i, event) in array(events, name)?.iter().enumerate() {
                let path = format!("sections.{name}.events[{i}]");
                resolve::event_kind(event, &path)?;
                builder.event_targets(event, &path)?;
            }
        }
    }
    Ok(())
}

struct PitchSettings {
    register: String,
    octave: i32,
    tonic: Option<i32>,
    chord_bass: bool,
}

impl Builder<'_> {
    fn gate(&self, id: &str, path: &str) -> Result<Quarter> {
        self.instrument(id)?
            .get("gate")
            .map_or_else(|| Ok(self.gate.clone()), |v| rational(v, path))
    }

    fn swing(&self, s: &Section, id: &str, path: &str) -> Result<Option<super::time::Swing>> {
        self.instrument(id)?.get("swing").map_or_else(
            || Ok(s.swing.clone()),
            |v| super::time::Swing::parse(v, path).map(Some),
        )
    }

    fn grid(
        &self,
        s: &Section,
        text: &str,
        length: &Quarter,
        drums: bool,
        id: &str,
    ) -> Result<Vec<(Quarter, Quarter, String)>> {
        Ok(time_cells(
            syntax::grid(text, s.meter, length, drums)?,
            self.swing(s, id, "instruments")?.as_ref(),
            length,
        ))
    }

    fn event_targets(&self, event: &Value, path: &str) -> Result<()> {
        let exists =
            |id: &str| self.doc["instruments"].get(id).is_some() || self.controls.kits.contains(id);
        if let Some(value) = event.get("instrument") {
            match value {
                Value::String(id) => {
                    if !exists(id) {
                        return Err(Error::new(
                            format!("{path}.instrument"),
                            format!("undefined instrument {id}"),
                        ));
                    }
                }
                Value::Array(ids) => {
                    for (index, id) in ids.iter().enumerate() {
                        let id = string(id, path)?;
                        if !exists(id) {
                            return Err(Error::new(
                                format!("{path}.instrument[{index}]"),
                                format!("undefined instrument {id}"),
                            ));
                        }
                    }
                }
                _ => {}
            }
        }
        if let Some(list) = event.get("except_instruments") {
            for (index, value) in array(list, path)?.iter().enumerate() {
                let id = string(value, path)?;
                if !exists(id) {
                    return Err(Error::new(
                        format!("{path}.except_instruments[{index}]"),
                        format!("undefined instrument {id}"),
                    ));
                }
            }
        }
        Ok(())
    }

    fn validate_control_target(
        &self,
        id: &str,
        target: &str,
        requirement: ControlTargetRequirement,
    ) -> Result<()> {
        if self.controls.audio.contains(id) {
            let message = if requirement == ControlTargetRequirement::Vst3OrKit {
                "audio instruments cannot receive performance controls"
            } else {
                "audio instruments cannot receive performance events"
            };
            return Err(Error::new(target, message));
        }
        match requirement {
            ControlTargetRequirement::Common => {
                if self.controls.members.contains_key(id) {
                    return Err(Error::new(
                        target,
                        "performance controls must target the kit id, not a kit member",
                    ));
                }
                if self.controls.kits.contains(id) {
                    return Ok(());
                }
                self.instrument(id)?;
                Ok(())
            }
            ControlTargetRequirement::BuiltInOnly => {
                if self.controls.kits.contains(id)
                    || self.controls.members.contains_key(id)
                    || self.controls.articulations.contains_key(id)
                {
                    return Err(Error::new(
                        target,
                        "parameter changes and parameter automation require a built-in instrument",
                    ));
                }
                self.instrument(id)?;
                Ok(())
            }
            ControlTargetRequirement::Vst3OrKit => {
                if self.controls.members.contains_key(id) {
                    return Err(Error::new(
                        target,
                        "performance controls must target the kit id, not a kit member",
                    ));
                }
                if self.controls.kits.contains(id) || self.controls.articulations.contains_key(id) {
                    return Ok(());
                }
                self.instrument(id)?;
                Err(Error::new(
                    target,
                    "articulation, cc, and cc automation require a VST3 source or kit",
                ))
            }
        }
    }

    fn relative_velocity(&self, value: &Value, base: i64, path: &str) -> Result<i64> {
        if let Some(text) = value.as_str() {
            let delta: i64 = text
                .parse()
                .map_err(|_| Error::new(path, "expected \"+N\" or \"-N\" velocity"))?;
            return Ok(base + delta);
        }
        let velocity = integer(value, path)?;
        if !(1..=127).contains(&velocity) {
            return Err(Error::new(path, "expected velocity 1..127"));
        }
        Ok(velocity)
    }

    fn push_event(
        &mut self,
        id: &str,
        at: Quarter,
        duration: Quarter,
        kind: EventKind,
        path: &str,
        token: SourceToken,
    ) -> Result<()> {
        if self.events.len() >= 1_000_000 {
            return Err(located_error(
                path,
                &token,
                None,
                "expanded score exceeds one million events",
            ));
        }
        self.events.push(Event {
            id: id.into(),
            at,
            duration,
            kind,
            source: path.into(),
            trigger: false,
            token,
            source_bar: None,
            velocity: 0,
        });
        Ok(())
    }

    fn push_control(
        &mut self,
        id: &str,
        at: Quarter,
        duration: Quarter,
        kind: MusicalEvent,
        path: &str,
    ) -> Result<()> {
        self.push_event(
            id,
            at,
            duration,
            EventKind::Ready(kind),
            path,
            SourceToken::default(),
        )
    }

    fn push_motion(&mut self, s: &Section, id: &str, motion: Motion) -> Result<()> {
        match motion.target {
            Target::Cc(number) => {
                let from = motion.from.to_u8().expect("validated cc value");
                let to = motion
                    .to
                    .unwrap_or(motion.from)
                    .to_u8()
                    .expect("validated cc value");
                if self.midi_controllers.len() >= 1_000_000 {
                    return Err(located_error(
                        &motion.path,
                        &motion.token,
                        None,
                        "expanded score exceeds one million events",
                    ));
                }
                let position = ControlPosition::at(s, &motion.at);
                self.midi_controllers.push(MidiControllerEvent {
                    source: id.into(),
                    number,
                    from,
                    to,
                    at: motion.at,
                    duration: motion.duration,
                    path: motion.path,
                    position,
                    token: motion.token,
                });
                Ok(())
            }
            Target::Parameter(parameter) => {
                let kind = if let Some(to) = motion.to {
                    MusicalEvent::ParameterRamp {
                        tick: 0,
                        duration_ticks: 0,
                        parameter,
                        from_value: motion.from,
                        to_value: to,
                    }
                } else {
                    MusicalEvent::ParameterChange {
                        tick: 0,
                        parameter,
                        native_value: motion.from,
                    }
                };
                self.push_event(
                    id,
                    motion.at,
                    motion.duration,
                    EventKind::Ready(kind),
                    &motion.path,
                    motion.token,
                )
            }
            Target::Performance(target) => {
                let kind = if let Some(to) = motion.to {
                    EventKind::Ramp(target, motion.from, to)
                } else {
                    EventKind::Ready(target.event(motion.from))
                };
                self.push_event(
                    id,
                    motion.at,
                    motion.duration,
                    kind,
                    &motion.path,
                    motion.token,
                )
            }
        }
    }

    fn pitch_settings(
        &self,
        id: &str,
        value: &Value,
        chord_bass: bool,
        path: &str,
    ) -> Result<PitchSettings> {
        let instrument = self.instrument(id)?;
        let register = value
            .get("register")
            .or_else(|| instrument.get("register"))
            .map_or(Ok("standard"), |v| string(v, path))?
            .to_owned();
        if !["standard", "bass"].contains(&register.as_str()) {
            return Err(Error::new(
                format!("{path}.register"),
                "register must be standard or bass",
            ));
        }
        let octave_raw = if let Some(v) = value.get("octave") {
            integer(v, path)?
        } else if let Some(v) = instrument.get("octave") {
            integer(v, path)?
        } else {
            i64::from(self.octave)
        };
        let octave =
            i32::try_from(octave_raw).map_err(|_| Error::new(path, "octave is out of range"))?;
        if !(-1..=9).contains(&octave) {
            return Err(Error::new(path, "octave must be -1..9"));
        }
        let tonic = value.get("tonic").map_or(Ok(None), |v| {
            Ok(Some(
                syntax::tonic(string(v, path)?).map_err(|e| e.at(path))?,
            ))
        })?;
        if chord_bass && tonic.is_some() {
            return Err(Error::new(
                path,
                "tonic cannot override chord_bass material",
            ));
        }
        Ok(PitchSettings {
            register,
            octave,
            tonic,
            chord_bass,
        })
    }

    fn validate_controls(&self) -> Result<()> {
        let mut controls: std::collections::BTreeMap<(&str, String), Vec<&Event>> =
            std::collections::BTreeMap::new();
        for event in &self.events {
            let key = match &event.kind {
                EventKind::Ready(MusicalEvent::Note { .. }) => continue,
                EventKind::Ready(MusicalEvent::SustainPedal { .. }) => "sustain".into(),
                EventKind::Ready(MusicalEvent::PitchBend { .. })
                | EventKind::Ramp(PerformanceTarget::PitchBend, ..) => "bend".into(),
                EventKind::Ready(MusicalEvent::ModWheel { .. })
                | EventKind::Ramp(PerformanceTarget::ModWheel, ..) => "wheel".into(),
                EventKind::Ready(MusicalEvent::Aftertouch { .. })
                | EventKind::Ramp(PerformanceTarget::Aftertouch, ..) => "aftertouch".into(),
                EventKind::Ready(
                    MusicalEvent::ParameterChange { parameter, .. }
                    | MusicalEvent::ParameterRamp { parameter, .. },
                ) => format!("parameter.{parameter}"),
            };
            controls.entry((&event.id, key)).or_default().push(event);
        }
        for events in controls.values_mut() {
            events.sort_by(|a, b| a.at.cmp(&b.at));
            for pair in events.windows(2) {
                let first_end = &pair[0].at + &pair[0].duration;
                let second_end = &pair[1].at + &pair[1].duration;
                if overlaps(&pair[0].at, &first_end, &pair[1].at, &second_end) {
                    return Err(located_error(
                        &pair[1].source,
                        &pair[1].token,
                        None,
                        "conflicting controls target the same instrument and parameter",
                    ));
                }
            }
        }
        Ok(())
    }
    fn instrument(&self, id: &str) -> Result<&Value> {
        self.doc["instruments"]
            .get(id)
            .ok_or_else(|| Error::new(format!("instruments.{id}"), "undefined instrument"))
    }

    fn articulation_control(
        &self,
        source: &str,
        name: &str,
        path: &str,
    ) -> Result<ArticulationControl> {
        let path = format!("{path}.name");
        if name == "default" {
            return Err(Error::new(
                path,
                "default is a return target and cannot be selected by an event",
            ));
        }
        self.controls
            .articulations
            .get(source)
            .and_then(|articulations| articulations.get(name))
            .copied()
            .ok_or_else(|| Error::new(path, format!("undefined articulation `{name}`")))
    }
    fn note(
        &mut self,
        id: &str,
        at: Quarter,
        duration: Quarter,
        note: i32,
        velocity: i64,
        path: &str,
    ) -> Result<()> {
        if self.events.len() >= 1_000_000 {
            return Err(Error::new(
                path,
                "expanded score exceeds one million events",
            ));
        }
        if !(0..=127).contains(&note) || duration <= q(0, 1) {
            return Err(Error::new(
                path,
                "expected MIDI note 0..127 and positive duration",
            ));
        }
        self.events.push(Event {
            id: id.into(),
            at,
            duration,
            kind: EventKind::Ready(MusicalEvent::Note {
                tick: 0,
                duration_ticks: 0,
                note: u8::try_from(note).expect("range checked"),
                velocity: 1,
            }),
            source: path.into(),
            trigger: false,
            token: SourceToken::default(),
            source_bar: None,
            velocity,
        });
        Ok(())
    }
    fn trigger(
        &mut self,
        id: &str,
        at: Quarter,
        duration: Quarter,
        velocity: i64,
        path: &str,
    ) -> Result<()> {
        let instrument_path = format!("instruments.{id}.trigger_note_midi");
        let instrument = self.instrument(id)?;
        let note = super::optional_int(instrument, "trigger_note_midi", 60, &instrument_path)?;
        if !(0..=127).contains(&note) {
            return Err(Error::new(
                path,
                format!(
                    "`{instrument_path}` must be MIDI 0..127 for a trigger at score quarter {at}"
                ),
            ));
        }
        self.note(
            id,
            at,
            duration,
            i32::try_from(note).map_err(|_| Error::new(path, "trigger note is out of range"))?,
            velocity,
            path,
        )?;
        self.events
            .last_mut()
            .expect("trigger note was inserted")
            .trigger = true;
        Ok(())
    }
    fn position(s: &Section, v: &Value, path: &str, allow_end: bool) -> Result<Quarter> {
        let bar = if v["bar"] == "last" {
            s.bars.len()
        } else {
            usize::try_from(integer(required(v, "bar", path)?, path)?)
                .map_err(|_| Error::new(path, "bar must be positive"))?
        };
        if bar == 0 || bar > s.bars.len() {
            return Err(Error::new(path, "bar is outside the section"));
        }
        let offset = position_offset(v, path)?;
        if offset < q(0, 1)
            || (offset > s.bars[bar - 1]
                || (offset == s.bars[bar - 1] && !(allow_end && bar == s.bars.len())))
        {
            return Err(Error::new(
                path,
                "step or offset must be within the selected bar",
            ));
        }
        Ok(s.bars[..bar - 1].iter().cloned().sum::<Quarter>() + offset)
    }
    fn duration(v: &Value, path: &str) -> Result<Quarter> {
        if v.get("duration_steps").is_some() && v.get("duration_quarters").is_some() {
            return Err(Error::new(
                path,
                "duration_steps and duration_quarters are mutually exclusive",
            ));
        }
        let duration = if let Some(v) = v.get("duration_quarters") {
            rational(v, path)?
        } else if let Some(v) = v.get("duration_steps") {
            rational(v, path)? / q(4, 1)
        } else {
            q(1, 4)
        };
        if duration <= q(0, 1) {
            return Err(Error::new(path, "duration must be positive"));
        }
        Ok(duration)
    }
    fn chords(&mut self, s: &Section) -> Result<()> {
        let path = format!("sections.{}.chords", s.name);
        let Some(chords) = s.value.get("chords") else {
            return Ok(());
        };
        let chords = array(chords, &path)?;
        if chords.len() != s.bars.len() {
            return Err(Error::new(
                path,
                "chord list must contain one entry per bar",
            ));
        }
        let interval = q(4, i64::from(s.meter.1));
        let mut cursor = s.start.clone();
        for (bar, length) in chords.iter().zip(&s.bars) {
            let slots = syntax::chords_bar(string(bar, &path)?, length, &interval)
                .map_err(|e| e.at(&path))?;
            for slot in slots {
                self.harmony.push((
                    &cursor + &slot.actual,
                    slot.chord,
                    s.tonic,
                    &cursor + &slot.offset,
                ));
            }
            cursor += length;
        }
        Ok(())
    }

    fn harmony_at(&self, at: &Quarter, path: &str) -> Result<(&syntax::Chord, i32)> {
        let entry = self.harmony.iter().rev().find(|(t, _, _, _)| t <= at);
        let (_, chord, tonic, _) =
            entry.ok_or_else(|| Error::new(path, "no chord exists at the requested time"))?;
        Ok((
            chord
                .as_ref()
                .ok_or_else(|| Error::new(path, "bass reference is invalid over NC"))?,
            *tonic,
        ))
    }
    fn bass_note(&self, id: &str, pitch: i32, base: i32, path: &str) -> Result<i32> {
        let instrument = self.instrument(id)?;
        let floor = optional_int(instrument, "bass_floor_midi", 28, path)?;
        let ceiling = optional_int(instrument, "bass_ceiling_midi", 39, path)?;
        let pc = i64::from(base);
        let note = floor + (pc - floor).rem_euclid(12);
        if note > ceiling {
            return Err(Error::new(path, "bass range contains no matching pitch"));
        }
        i32::try_from(note + i64::from(pitch))
            .map_err(|_| Error::new(path, "bass pitch is out of range"))
    }
    fn section(&mut self, s: &Section) -> Result<()> {
        let path = format!("sections.{}", s.name);
        let velocity = optional_int(&s.value, "velocity", 100, &path)?;
        self.pedal_instruments.clear();
        if let Some(parts) = s.value.get("parts") {
            for (name, part) in object(parts, &path)? {
                if part.is_null() {
                    continue;
                }
                self.part(s, name, part, velocity, &format!("{path}.parts.{name}"))?;
            }
        }
        if let Some(drums) = s.value.get("drums") {
            self.drums(s, drums, velocity, &format!("{path}.drums"))?;
        }
        let mut transforms = Vec::new();
        if let Some(events) = s.value.get("events") {
            for (i, v) in array(events, &path)?.iter().enumerate() {
                let p = format!("{path}.events[{i}]");
                resolve::event_kind(v, &p)?;
                if matches!(v["kind"].as_str(), Some("silence" | "dynamics")) {
                    transforms.push((v.clone(), p));
                } else {
                    self.event(s, v, velocity, &p)?;
                }
            }
        }
        for (v, p) in transforms {
            self.transforms.push((s.start.clone(), v, p));
        }
        Ok(())
    }

    fn part(
        &mut self,
        s: &Section,
        name: &str,
        part: &Value,
        section_velocity: i64,
        path: &str,
    ) -> Result<()> {
        let id = part
            .get("instrument")
            .map_or(Ok(name), |v| string(v, path))?
            .to_owned();
        self.instrument(&id)?;
        let phrase_value = required(part, "phrase", path)?;
        let material = if let Some(reference) = phrase_value.as_str() {
            let mut material = resolve::phrase(&self.doc["phrases"], reference, path)?;
            if let Some(range) = part.get("slice_items") {
                let (start, end) = bar_range(range, material.items.len(), path)?;
                material.items = material.items[start - 1..end].to_vec();
                if start != 1 {
                    material.pickup = q(0, 1);
                }
            }
            material
        } else {
            let chord_bass = part.get("relative_to").and_then(Value::as_str) == Some("chord_bass");
            let pickup = part
                .get("pickup_steps")
                .map_or(Ok(q(0, 1)), |v| Ok(rational(v, path)? / q(4, 1)))?;
            resolve::inline_phrase(
                &self.doc["phrases"],
                phrase_value,
                true,
                chord_bass,
                pickup,
                &format!("{path}.phrase"),
            )?
        };
        let settings = self.pitch_settings(&id, part, material.chord_bass, path)?;
        let transpose = signed_int(part, "transpose", 0, path)?;
        let velocity = match part.get("velocity") {
            None => section_velocity,
            Some(v) => self.relative_velocity(v, section_velocity, &format!("{path}.velocity"))?,
        };
        let at_bar = match part.get("at_bar") {
            None => 1,
            Some(v) => bar_number(v, s.bars.len(), &format!("{path}.at_bar"))?,
        };
        let start_offset: Quarter = s.bars[..at_bar - 1].iter().cloned().sum();
        let available = &s.length - &start_offset;
        self.phrase_notes(
            s,
            &id,
            &settings,
            &material,
            part,
            &start_offset,
            velocity,
            transpose,
            path,
            true,
            &available,
        )?;
        if let Some(pedal) = part.get("pedal") {
            self.pedal(s, &id, pedal, at_bar, &start_offset, &available, path)?;
        }
        if let Some(automation) = part.get("automation") {
            self.part_automation(s, &id, automation, &start_offset, &available, path)?;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn pedal(
        &mut self,
        s: &Section,
        id: &str,
        pedal: &Value,
        at_bar: usize,
        start_offset: &Quarter,
        length: &Quarter,
        path: &str,
    ) -> Result<()> {
        let pedal_path = format!("{path}.pedal");
        if !self.pedal_instruments.insert(id.to_owned()) {
            return Err(Error::new(
                &pedal_path,
                "multiple parts with pedal for the same instrument in one section",
            ));
        }
        self.validate_control_target(id, &pedal_path, ControlTargetRequirement::Common)?;
        let interval = q(4, i64::from(s.meter.1));
        let range_bars = s.bars.len() - at_bar + 1;
        let section_end = &s.start + start_offset + length;
        let mut down = false;
        let mut previous_p: Option<Quarter> = None;
        let mut bar_start = start_offset.clone();
        for (index, bar_length) in s.bars[at_bar - 1..].iter().enumerate() {
            let text = phrase_bar(pedal, index, range_bars, &pedal_path)?.to_owned();
            let cells =
                syntax::pedal_bar(&text, bar_length, &interval).map_err(|e| e.at(&pedal_path))?;
            let grid_cells: Vec<syntax::GridCell> = cells
                .into_iter()
                .map(|cell| syntax::GridCell {
                    at: cell.at,
                    duration: q(1, 4),
                    token: cell.mark.to_string(),
                    token_offset: cell.token_offset,
                    tuplet: None,
                })
                .collect();
            let warped = time_cells_with_offsets(
                grid_cells,
                self.swing(s, id, &pedal_path)?.as_ref(),
                bar_length,
            );
            for (at_in_bar, _, token, token_offset) in warped {
                let at_abs = &s.start + &bar_start + &at_in_bar;
                match token.as_str() {
                    "p" => {
                        if down {
                            let release = previous_p
                                .clone()
                                .expect("down implies a press")
                                .max(&at_abs - &q(1, 32));
                            self.push_control(
                                id,
                                release,
                                q(0, 1),
                                MusicalEvent::SustainPedal {
                                    tick: 0,
                                    down: false,
                                },
                                &pedal_path,
                            )?;
                            self.events
                                .last_mut()
                                .expect("pedal release")
                                .token
                                .token_offset = Some(token_offset);
                        }
                        self.push_control(
                            id,
                            at_abs.clone(),
                            q(0, 1),
                            MusicalEvent::SustainPedal {
                                tick: 0,
                                down: true,
                            },
                            &pedal_path,
                        )?;
                        self.events
                            .last_mut()
                            .expect("pedal press")
                            .token
                            .token_offset = Some(token_offset);
                        down = true;
                        previous_p = Some(at_abs);
                    }
                    "-" => {
                        if !down {
                            return Err(Error::new(
                                &pedal_path,
                                "pedal sustain without a preceding pedal press",
                            )
                            .with_token_location(
                                &pedal_path,
                                token_offset,
                                "-",
                            ));
                        }
                    }
                    "." => {
                        if down {
                            self.push_control(
                                id,
                                at_abs,
                                q(0, 1),
                                MusicalEvent::SustainPedal {
                                    tick: 0,
                                    down: false,
                                },
                                &pedal_path,
                            )?;
                            self.events
                                .last_mut()
                                .expect("pedal release")
                                .token
                                .token_offset = Some(token_offset);
                            down = false;
                        }
                    }
                    _ => unreachable!("pedal cells are validated by the parser"),
                }
            }
            bar_start += bar_length;
        }
        if down {
            let release = previous_p
                .expect("down implies a press")
                .max(&section_end - &q(1, 32));
            self.push_control(
                id,
                release,
                q(0, 1),
                MusicalEvent::SustainPedal {
                    tick: 0,
                    down: false,
                },
                &pedal_path,
            )?;
        }
        Ok(())
    }

    fn part_automation(
        &mut self,
        s: &Section,
        id: &str,
        automation: &Value,
        start_offset: &Quarter,
        available: &Quarter,
        path: &str,
    ) -> Result<()> {
        let automation_path = format!("{path}.automation");
        for (key, value) in object(automation, &automation_path)? {
            let target_path = format!("{automation_path}.{key}");
            let target = Target::parse(key);
            self.validate_control_target(id, &target_path, target.requirement())?;
            match value {
                Value::Number(_) => {
                    let from = target.value(value, &target_path)?;
                    let at = &s.start + start_offset;
                    self.push_motion(
                        s,
                        id,
                        Motion {
                            target,
                            at,
                            duration: q(0, 1),
                            from,
                            to: None,
                            path: target_path,
                            token: SourceToken::default(),
                        },
                    )?;
                }
                Value::String(_) | Value::Array(_) => {
                    let items = match value {
                        Value::String(text) => vec![resolve::PhraseItem {
                            text: text.clone(),
                            path: target_path.clone(),
                            shift: q(0, 1),
                            source_item: 1,
                            replaced: None,
                        }],
                        Value::Array(list) => list
                            .iter()
                            .enumerate()
                            .map(|(index, item)| resolve::PhraseItem {
                                text: item.as_str().expect("validated automation item").to_owned(),
                                path: format!("{target_path}[{index}]"),
                                shift: q(0, 1),
                                source_item: index + 1,
                                replaced: None,
                            })
                            .collect(),
                        _ => unreachable!("validated automation value"),
                    };
                    let material = resolve::Phrase {
                        items,
                        chord_bass: false,
                        pickup: q(0, 1),
                    };
                    let (cells, _) = self.expanded_cells(
                        s,
                        id,
                        &material,
                        &target_path,
                        true,
                        available,
                        start_offset,
                        true,
                    )?;
                    for cell in cells {
                        let at = &s.start + start_offset + &cell.at;
                        let position = ControlPosition::at(s, &at);
                        let value = syntax::automation_value(&cell.token);
                        let token = SourceToken {
                            spelling: Some(cell.token),
                            token_offset: Some(cell.token_offset),
                        };
                        let token_error = |error: Error| {
                            located_error(
                                &cell.source_path,
                                &token,
                                Some(&position),
                                &error.message,
                            )
                        };
                        let value = value.map_err(token_error)?;
                        let (from_value, to_value, duration) = match value {
                            syntax::AutomationValue::Hold => continue,
                            syntax::AutomationValue::Set(value) => (value, None, q(0, 1)),
                            syntax::AutomationValue::Ramp(from, to) => {
                                (from, Some(to), cell.duration)
                            }
                        };
                        let read = |value: &Value| {
                            target.value(value, &cell.source_path).map_err(token_error)
                        };
                        let from = read(&from_value)?;
                        let to = to_value.map(|value| read(&value)).transpose()?;
                        self.push_motion(
                            s,
                            id,
                            Motion {
                                target: target.clone(),
                                at,
                                duration,
                                from,
                                to,
                                path: cell.source_path,
                                token,
                            },
                        )?;
                    }
                }
                _ => unreachable!("validated automation value"),
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn phrase_notes(
        &mut self,
        s: &Section,
        id: &str,
        settings: &PitchSettings,
        material: &resolve::Phrase,
        v: &Value,
        offset: &Quarter,
        velocity: i64,
        transpose: i32,
        path: &str,
        full: bool,
        available: &Quarter,
    ) -> Result<()> {
        let looping = v.get("loop").and_then(Value::as_bool).unwrap_or(false);
        let (cells, cursor) =
            self.expanded_cells(s, id, material, path, full, available, offset, looping)?;
        let (slice_start, slice_end) = slice_range(v, path, &cursor)?;
        let origin = if v.get("slice_steps").is_some() {
            slice_start.clone()
        } else {
            material.pickup.clone()
        };
        let spans = syntax::spans_with_source(cells)
            .map_err(|error| contextualize_phrase_error(error, s, offset, &slice_start))?;
        let take = optional_int(v, "take_notes", i64::MAX, path)?;
        if take <= 0 {
            return Err(Error::new(path, "take_notes must be positive"));
        }
        let selected = spans
            .into_iter()
            .map(|mut span| {
                span.at += &span.shift;
                span
            })
            .filter(|span| {
                v.get("slice_steps").is_none() || (span.at >= slice_start && span.at < slice_end)
            })
            .take(usize::try_from(take).unwrap_or(usize::MAX))
            .map(|mut span| {
                if v.get("slice_steps").is_some() {
                    span.duration = span.duration.min(&slice_end - &span.at);
                }
                span
            })
            .collect();
        let articulations = self.instrument(id)?["articulations"].clone();
        for span in syntax::articulate(
            selected,
            &self.gate(id, path)?,
            &slice_end,
            path,
            &articulations,
        )
        .map_err(|error| contextualize_phrase_error(error, s, offset, &slice_start))?
        {
            let syntax::Span {
                at,
                duration,
                token,
                source_path,
                token_offset,
                source_bar,
                ..
            } = span;
            let source_path = source_path.as_deref().unwrap_or(path);
            let performance_position = offset + at.clone() - &origin;
            let (bar, step) = section_bar_step(s, &performance_position);
            let located = |error: Error| {
                error
                    .with_token_location(source_path, token_offset.unwrap_or(0), &token)
                    .with_score_context(&s.name, s.occurrence, bar, step.clone())
            };
            let at_abs = &s.start + &performance_position;
            if at_abs < q(0, 1) {
                return Err(located(Error::new(
                    source_path,
                    "phrase note begins before score",
                )));
            }
            let parsed = syntax::note(&token).map_err(located)?;
            let outer_velocity = articulation_velocity(
                parsed.accent,
                parsed.staccato,
                parsed.tenuto,
                &articulations,
                source_path,
            )?;
            let tone_accent_velocity =
                articulation_velocity(true, false, false, &articulations, source_path)?;
            let mut seen = BTreeSet::new();
            for tone in &parsed.tones {
                let pitch_value = self
                    .pitch(s, id, settings, tone.pitch, &at_abs, source_path)
                    .and_then(|pitch| transposed(pitch, transpose, source_path))
                    .map_err(located)?;
                if !seen.insert(pitch_value) {
                    continue;
                }
                let mut note_velocity = tone
                    .velocity
                    .unwrap_or_else(|| parsed.velocity.unwrap_or(velocity));
                note_velocity += outer_velocity;
                if tone.accent {
                    note_velocity += tone_accent_velocity;
                }
                self.note(
                    id,
                    at_abs.clone(),
                    duration.clone(),
                    pitch_value,
                    note_velocity,
                    source_path,
                )
                .map_err(located)?;
                let event = self.events.last_mut().expect("emitted note");
                event.token = SourceToken {
                    spelling: Some(token.clone()),
                    token_offset,
                };
                event.source_bar = source_bar;
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn expanded_cells(
        &self,
        s: &Section,
        id: &str,
        material: &resolve::Phrase,
        path: &str,
        full: bool,
        available: &Quarter,
        offset: &Quarter,
        looping: bool,
    ) -> Result<(Vec<syntax::PhraseCell>, Quarter)> {
        let (mut cells, mut cursor) = Self::phrase_cells(s, material, &q(0, 1))?;
        if material.pickup >= cursor {
            return Err(Error::new(path, "pickup_steps must be shorter than phrase"));
        }
        let body = &cursor - &material.pickup;
        if full {
            let repeats = available / &body;
            if (!looping && body != *available)
                || (looping && (!repeats.is_integer() || repeats < q(1, 1)))
            {
                let message = if looping {
                    "phrase length must match part length or divide it"
                } else {
                    "phrase length must match part length or divide it with loop"
                };
                return Err(Error::new(path, message));
            }
            let count = if looping {
                repeats
                    .to_usize()
                    .filter(|n| *n <= 1_000_000)
                    .ok_or_else(|| Error::new(path, "too many phrase repetitions"))?
            } else {
                1
            };
            for index in 1..count {
                let delta = &body * q(i64::try_from(index).expect("bounded repeat"), 1);
                let (repeated, length) = Self::phrase_cells(s, material, &delta)?;
                if length != cursor {
                    return Err(Error::new(
                        path,
                        "repeated phrase length must remain constant",
                    ));
                }
                cells.extend(
                    repeated
                        .into_iter()
                        .filter(|cell| cell.at >= &delta + &material.pickup),
                );
            }
            cursor = &material.pickup + available;
            let swing = self.swing(s, id, path)?;
            for cell in &mut cells {
                let start = offset + &cell.at - &material.pickup;
                let end = &start + &cell.duration;
                if let Some((group, duration)) = &cell.tuplet {
                    let group_abs = offset + group - &material.pickup;
                    let a = warp_section(&group_abs, s, swing.as_ref());
                    let b = warp_section(&(&group_abs + duration), s, swing.as_ref());
                    let map = |at: &Quarter| &a + (at - &group_abs) / duration * (&b - &a);
                    cell.at = map(&start) - offset + &material.pickup;
                    cell.duration = map(&end) - map(&start);
                } else {
                    cell.at = warp_section(&start, s, swing.as_ref()) - offset + &material.pickup;
                    cell.duration = warp_section(&end, s, swing.as_ref())
                        - warp_section(&start, s, swing.as_ref());
                }
            }
        }
        Ok((cells, cursor))
    }

    fn phrase_cells(
        s: &Section,
        material: &resolve::Phrase,
        offset: &Quarter,
    ) -> Result<(Vec<syntax::PhraseCell>, Quarter)> {
        let mut boundaries = vec![q(0, 1)];
        for length in &s.bars {
            boundaries.push(boundaries.last().expect("boundary") + length);
        }
        let mut cursor = offset - &material.pickup;
        let mut cells = Vec::new();
        for item in &material.items {
            let parsed = syntax::pattern(&item.text, s.meter, &boundaries, &cursor, false)
                .map_err(|e| e.at(&item.path))?;
            let length = parsed
                .last()
                .map(|c| &c.at + &c.duration)
                .expect("nonempty pattern");
            let mut previous = item.replaced.as_deref();
            while let Some(replaced) = previous {
                let source = syntax::pattern(&replaced.text, s.meter, &boundaries, &cursor, false)
                    .map_err(|e| e.at(&replaced.path))?;
                if source.last().map(|c| &c.at + &c.duration) != Some(length.clone()) {
                    return Err(Error::new(
                        &item.path,
                        "replacement item length must equal source length",
                    ));
                }
                previous = replaced.replaced.as_deref();
            }
            for cell in parsed {
                cells.push(syntax::PhraseCell {
                    at: &cursor + &cell.at + &material.pickup,
                    duration: cell.duration,
                    token: cell.token,
                    source_path: item.path.clone(),
                    token_offset: cell.token_offset,
                    source_item: item.source_item,
                    shift: item.shift.clone(),
                    tuplet: cell
                        .tuplet
                        .map(|(group, duration)| (&cursor + group + &material.pickup, duration)),
                });
            }
            cursor += length;
        }
        Ok((cells, cursor + &material.pickup - offset))
    }

    fn pitch(
        &self,
        s: &Section,
        id: &str,
        settings: &PitchSettings,
        pitch: syntax::Pitch<'_>,
        at: &Quarter,
        path: &str,
    ) -> Result<i32> {
        let tonic = settings.tonic.unwrap_or(s.tonic);
        let (base, interval) = match pitch {
            syntax::Pitch::ChordTone(role) => {
                let (chord, section_tonic) = self.harmony_at(at, path)?;
                (
                    (section_tonic + chord.root).rem_euclid(12),
                    syntax::chord_tone_interval(chord, role).map_err(|e| e.at(path))?,
                )
            }
            syntax::Pitch::Degree(interval) => {
                let base = if settings.chord_bass {
                    let (chord, section_tonic) = self.harmony_at(at, path)?;
                    (section_tonic + chord.bass).rem_euclid(12)
                } else {
                    tonic
                };
                (base, interval)
            }
        };
        if settings.register == "bass" {
            self.bass_note(id, interval, base, path)
        } else {
            Ok((settings.octave + 1) * 12 + base + interval)
        }
    }

    fn drums(
        &mut self,
        s: &Section,
        value: &Value,
        section_velocity: i64,
        path: &str,
    ) -> Result<()> {
        let def = resolve::drums_definition(self.doc, value, path)?;
        let base_path = value
            .as_str()
            .map_or_else(|| path.to_owned(), |name| format!("drums.{name}"));
        let base_velocity = match def.get("velocity") {
            None => section_velocity,
            Some(v) => {
                self.relative_velocity(v, section_velocity, &format!("{base_path}.velocity"))?
            }
        };
        let overrides = def.get("overrides").cloned();
        let mut cursor = s.start.clone();
        for (i, length) in s.bars.iter().enumerate() {
            let mut instruments = BTreeMap::new();
            for (id, pattern) in object(&def, path)? {
                if !resolve::DRUM_RESERVED_KEYS.contains(&id.as_str()) {
                    instruments.insert(id.clone(), pattern.clone());
                }
            }
            let mut overridden = BTreeSet::new();
            if let Some(overrides) = &overrides {
                for entry in array(overrides, path)? {
                    if condition(&entry["when"], i + 1, s.bars.len(), path)? {
                        for (id, pattern) in object(entry, path)? {
                            if id == "when" {
                                continue;
                            }
                            if !overridden.insert(id.clone()) {
                                return Err(Error::new(
                                    path,
                                    "multiple overrides target the same instrument and bar",
                                ));
                            }
                            instruments.insert(id.clone(), pattern.clone());
                        }
                    }
                }
            }
            for (id, pattern) in instruments {
                self.instrument(&id)?;
                let p = format!("{base_path}.{id}");
                let text = phrase_bar(&pattern, i, s.bars.len(), &p)?.to_owned();
                for (at, unit, token) in self
                    .grid(s, &text, length, true, &id)
                    .map_err(|e| e.at(&p))?
                {
                    let velocity = match token.as_str() {
                        "." => continue,
                        "g" => base_velocity - 55,
                        "o" => base_velocity - 30,
                        "x" => base_velocity,
                        "X" => base_velocity + 20,
                        _ => {
                            return Err(Error::new(&p, "drum cells must be ., g, o, x, or X"));
                        }
                    };
                    self.trigger(
                        &id,
                        &cursor + at,
                        &unit * &self.gate(&id, &p)?,
                        velocity,
                        &p,
                    )?;
                }
            }
            cursor += length;
        }
        Ok(())
    }

    #[allow(clippy::too_many_lines)]
    fn event(&mut self, s: &Section, v: &Value, section_velocity: i64, path: &str) -> Result<()> {
        let kind = text_field(v, "kind", path)?;
        let allow_end = matches!(
            kind,
            "sustain" | "pitch_bend" | "mod_wheel" | "aftertouch" | "cc" | "parameter_change"
        );
        let offset = Self::position(s, required(v, "at", path)?, path, allow_end)?;
        let at = &s.start + &offset;
        let duration = Self::duration(v, path)?;

        if kind == "phrase" {
            let id = text_field(v, "instrument", path)?.to_owned();
            self.instrument(&id)?;
            let material =
                resolve::phrase(&self.doc["phrases"], text_field(v, "phrase", path)?, path)?;
            let settings = self.pitch_settings(&id, v, material.chord_bass, path)?;
            let velocity = optional_int(v, "velocity", section_velocity, path)?;
            let transpose = signed_int(v, "transpose", 0, path)?;
            return self.phrase_notes(
                s,
                &id,
                &settings,
                &material,
                v,
                &offset,
                velocity,
                transpose,
                path,
                false,
                &q(0, 1),
            );
        }
        if kind == "articulation" {
            if v.get("duration_steps").is_none() && v.get("duration_quarters").is_none() {
                return Err(Error::new(
                    path,
                    "duration_steps or duration_quarters is required",
                ));
            }
            let id = text_field(v, "instrument", path)?;
            self.validate_control_target(
                id,
                &format!("{path}.instrument"),
                ControlTargetRequirement::Vst3OrKit,
            )?;
            let source = id.to_owned();
            let name = text_field(v, "name", path)?;
            self.articulation_control(&source, name, path)?;
            let end = &at + &duration;
            if at < s.start || end > s.start.clone() + s.length.clone() {
                return Err(Error::new(path, "articulation exceeds section"));
            }
            self.articulation_intervals.push(ArticulationInterval {
                source,
                name: name.to_owned(),
                start: at.clone(),
                end,
                path: path.to_owned(),
                position: ControlPosition::at(s, &at),
            });
            return Ok(());
        }
        if kind == "hit" {
            let velocity = optional_int(v, "velocity", section_velocity, path)?;
            let ids = match required(v, "instrument", path)? {
                Value::String(id) => vec![id.clone()],
                Value::Array(list) => list
                    .iter()
                    .map(|item| string(item, path).map(str::to_owned))
                    .collect::<Result<Vec<_>>>()?,
                _ => {
                    return Err(Error::new(
                        path,
                        "hit instrument must be a string or string array",
                    ));
                }
            };
            for id in ids {
                self.trigger(&id, at.clone(), duration.clone(), velocity, path)?;
            }
            return Ok(());
        }
        let id = text_field(v, "instrument", path)?.to_owned();
        if kind == "sustain" {
            let down = required(v, "down", path)?
                .as_bool()
                .ok_or_else(|| Error::new(path, "down must be boolean"))?;
            self.validate_control_target(
                &id,
                &format!("{path}.instrument"),
                ControlTargetRequirement::Common,
            )?;
            return self.push_control(
                &id,
                at,
                q(0, 1),
                MusicalEvent::SustainPedal { tick: 0, down },
                path,
            );
        }
        if kind == "automation" {
            let target = match v.get("control") {
                Some(_) => Target::parse(text_field(v, "control", path)?),
                None => Target::Parameter(text_field(v, "parameter", path)?.to_owned()),
            };
            let from = target.value(
                required(v, "from_value", path)?,
                &format!("{path}.from_value"),
            )?;
            let to = target.value(required(v, "to_value", path)?, &format!("{path}.to_value"))?;
            self.validate_control_target(&id, &format!("{path}.instrument"), target.requirement())?;
            if !matches!(target, Target::Parameter(_)) && &at + &duration > &s.start + &s.length {
                return Err(Error::new(path, "automation exceeds section"));
            }
            return self.push_motion(
                s,
                &id,
                Motion {
                    target,
                    at,
                    duration,
                    from,
                    to: Some(to),
                    path: path.to_owned(),
                    token: SourceToken::default(),
                },
            );
        }
        let (target, value_field) = match kind {
            "pitch_bend" => (Target::Performance(PerformanceTarget::PitchBend), "value"),
            "mod_wheel" => (Target::Performance(PerformanceTarget::ModWheel), "value"),
            "aftertouch" => (Target::Performance(PerformanceTarget::Aftertouch), "value"),
            "parameter_change" => (
                Target::Parameter(text_field(v, "parameter", path)?.to_owned()),
                "native_value",
            ),
            "cc" => {
                let path_number = format!("{path}.number");
                let number = integer(required(v, "number", path)?, &path_number)?;
                let number = u8::try_from(number)
                    .ok()
                    .filter(|number| *number <= 127)
                    .ok_or_else(|| Error::new(&path_number, "cc number must be 0..127"))?;
                (Target::Cc(number), "value")
            }
            _ => return Err(Error::new(path, "unknown event kind")),
        };
        let value_path = format!("{path}.{value_field}");
        let value = target.value(required(v, value_field, path)?, &value_path)?;
        self.validate_control_target(&id, &format!("{path}.instrument"), target.requirement())?;
        self.push_motion(
            s,
            &id,
            Motion {
                target,
                at,
                duration: q(0, 1),
                from: value,
                to: None,
                path: path.to_owned(),
                token: SourceToken::default(),
            },
        )
    }

    fn apply_dynamics(&mut self) -> Result<()> {
        for (id, start, end, from, to, path) in &self.dynamics {
            for (other, a, b, _, _, other_path) in &self.dynamics {
                if path != other_path && id == other && start < b && a < end {
                    return Err(Error::new(path, "overlapping dynamics for instrument"));
                }
            }
            for event in &mut self.events {
                if event.id == *id
                    && event.at >= *start
                    && event.at < *end
                    && matches!(event.kind, EventKind::Ready(MusicalEvent::Note { .. }))
                {
                    let delta = q(*from, 1) + (&event.at - start) / (end - start) * q(to - from, 1);
                    event.velocity += delta.round().to_i64().expect("bounded dynamics");
                }
            }
        }
        let mut warnings = Vec::new();
        for event in &mut self.events {
            if matches!(event.kind, EventKind::Ready(MusicalEvent::Note { .. }))
                && !(1..=127).contains(&event.velocity)
            {
                let clamped = event.velocity.clamp(1, 127);
                warnings.push(super::ScoreWarning {
                    path: event.source.clone(),
                    message: format!("velocity {} clamped to {clamped}", event.velocity),
                });
                event.velocity = clamped;
            }
        }
        self.warnings.extend(warnings);
        Ok(())
    }

    fn offset_timing(&mut self, end: &Quarter) -> Result<()> {
        for event in &mut self.events {
            let path = format!("instruments.{}.timing_offset_steps", event.id);
            let Some(offset) = self.doc["instruments"][&event.id].get("timing_offset_steps") else {
                continue;
            };
            event.at += rational(offset, &path)? / q(4, 1);
            if event.at < q(0, 1) || event.at >= *end {
                return Err(located_error(
                    &event.source,
                    &event.token,
                    None,
                    "timing offset places event outside score",
                ));
            }
            if matches!(event.kind, EventKind::Ready(MusicalEvent::Note { .. })) {
                event.duration = event.duration.clone().min(end - &event.at);
            }
        }
        for interval in &mut self.articulation_intervals {
            let path = format!("instruments.{}.timing_offset_steps", interval.source);
            let Some(offset) = self.doc["instruments"]
                .get(&interval.source)
                .and_then(|instrument| instrument.get("timing_offset_steps"))
            else {
                continue;
            };
            let offset = rational(offset, &path)? / q(4, 1);
            interval.start += &offset;
            interval.end += &offset;
            if interval.start < q(0, 1) || interval.end > *end {
                return Err(Error::new(
                    &interval.path,
                    "timing offset places articulation outside score",
                ));
            }
        }
        for event in &mut self.midi_controllers {
            let path = format!("instruments.{}.timing_offset_steps", event.source);
            let Some(offset) = self.doc["instruments"]
                .get(&event.source)
                .and_then(|instrument| instrument.get("timing_offset_steps"))
            else {
                continue;
            };
            event.at += rational(offset, &path)? / q(4, 1);
            if event.at < q(0, 1) || event.at > *end {
                return Err(located_error(
                    &event.path,
                    &event.token,
                    Some(&event.position),
                    "timing offset places cc outside score",
                ));
            }
        }
        Ok(())
    }

    fn resolve_performance_controls(
        &self,
        end: &Quarter,
        timeline: &PerformanceEvents,
    ) -> Result<Vec<PerformanceControl>> {
        let mut intervals = self.articulation_intervals.iter().collect::<Vec<_>>();
        intervals.sort_by(|left, right| {
            (left.source.as_str(), &left.start, &left.end).cmp(&(
                right.source.as_str(),
                &right.start,
                &right.end,
            ))
        });
        for pair in intervals.windows(2) {
            if pair[0].source == pair[1].source
                && overlaps(&pair[0].start, &pair[0].end, &pair[1].start, &pair[1].end)
            {
                return Err(Error::new(
                    &pair[1].path,
                    "articulation intervals overlap for the same source",
                ));
            }
        }

        let physical = |id: &str| {
            self.controls
                .members
                .get(id)
                .cloned()
                .unwrap_or_else(|| id.to_owned())
        };
        let mut midi_intervals = Vec::new();
        for event in &self.events {
            let number = match &event.kind {
                EventKind::Ready(MusicalEvent::ModWheel { .. })
                | EventKind::Ramp(PerformanceTarget::ModWheel, ..) => 1,
                EventKind::Ready(MusicalEvent::SustainPedal { .. }) => 64,
                _ => continue,
            };
            midi_intervals.push(MidiInterval {
                source: physical(&event.id),
                number,
                start: &event.at,
                end: &event.at + &event.duration,
                path: &event.source,
                token: &event.token,
                position: None,
            });
        }
        for event in &self.midi_controllers {
            midi_intervals.push(MidiInterval {
                source: physical(&event.source),
                number: event.number,
                start: &event.at,
                end: &event.at + &event.duration,
                path: &event.path,
                token: &event.token,
                position: Some(&event.position),
            });
        }
        midi_intervals.sort_by(|left, right| {
            (left.source.as_str(), left.number, left.start).cmp(&(
                right.source.as_str(),
                right.number,
                right.start,
            ))
        });
        for pair in midi_intervals.windows(2) {
            if pair[0].source != pair[1].source || pair[0].number != pair[1].number {
                continue;
            }
            if !overlaps(pair[0].start, &pair[0].end, pair[1].start, &pair[1].end) {
                continue;
            }
            let interval = &pair[1];
            return Err(located_error(
                interval.path,
                interval.token,
                interval.position,
                "conflicting controls target the same instrument and parameter",
            ));
        }

        for interval in &intervals {
            let control =
                self.articulation_control(&interval.source, &interval.name, &interval.path)?;
            let ArticulationControl::Controller { number, .. } = control else {
                continue;
            };
            for midi in &midi_intervals {
                if midi.source != interval.source || midi.number != number {
                    continue;
                }
                if !overlaps(&interval.start, &interval.end, midi.start, &midi.end) {
                    continue;
                }
                return if midi.start >= &interval.start {
                    Err(located_error(
                        midi.path,
                        midi.token,
                        midi.position,
                        "control conflicts with an articulation interval",
                    ))
                } else {
                    Err(located_error(
                        &interval.path,
                        &SourceToken::default(),
                        Some(&interval.position),
                        "control conflicts with an articulation interval",
                    ))
                };
            }
        }

        let make = |source: &str,
                    at: &Quarter,
                    kind: PerformanceControlKind,
                    path: &str,
                    position: &ControlPosition,
                    sort_order: u8|
         -> Result<PerformanceControl> {
            let tick = tick(at, timeline.ticks_per_beat)?;
            if tick > timeline.length_ticks {
                return Err(located_error(
                    path,
                    &SourceToken::default(),
                    Some(position),
                    "performance control exceeds score",
                ));
            }
            Ok(PerformanceControl {
                source: source.to_owned(),
                tick,
                at_quarters: at.to_string(),
                kind,
                sort_order,
                path: path.to_owned(),
                section: position.section.clone(),
                occurrence: position.occurrence,
                bar: position.bar,
                step: position.step.clone(),
                line: 0,
                column: 0,
                token_offset: None,
                spelling: None,
            })
        };
        let mut controls = Vec::new();
        let mut baselines = BTreeSet::<String>::new();
        for interval in &intervals {
            let control =
                self.articulation_control(&interval.source, &interval.name, &interval.path)?;
            if matches!(
                control,
                ArticulationControl::KeySwitch {
                    mode: KeySwitchMode::Latch,
                    ..
                }
            ) {
                baselines.insert(interval.source.clone());
            }
        }
        for interval in &intervals {
            let control =
                self.articulation_control(&interval.source, &interval.name, &interval.path)?;
            if matches!(control, ArticulationControl::KeySwitch { .. })
                && interval.start <= q(1, 32)
            {
                baselines.remove(&interval.source);
            }
        }
        for source in baselines {
            let definition_path = format!("{}.default", self.controls.articulation_paths[&source]);
            let Some(ArticulationControl::KeySwitch {
                note,
                mode: KeySwitchMode::Latch,
            }) = self.controls.articulations[&source].get("default").copied()
            else {
                return Err(Error::new(
                    &definition_path,
                    "latch articulation requires a default key switch",
                ));
            };
            controls.push(make(
                &source,
                &q(0, 1),
                PerformanceControlKind::KeySwitch {
                    note,
                    mode: KeySwitchMode::Latch,
                    down: true,
                },
                &definition_path,
                &ControlPosition::default(),
                3,
            )?);
        }
        for (index, interval) in intervals.iter().enumerate() {
            let control =
                self.articulation_control(&interval.source, &interval.name, &interval.path)?;
            // The preceding interval bounds the send tick; only exact adjacency continues it.
            let preceding = index
                .checked_sub(1)
                .and_then(|index| intervals.get(index))
                .filter(|preceding| preceding.source == interval.source);
            let previous = preceding.filter(|previous| previous.end == interval.start);
            let next = intervals
                .get(index + 1)
                .filter(|next| next.source == interval.source && next.start == interval.end);
            let control_of = |interval: &ArticulationInterval| {
                self.controls
                    .articulations
                    .get(&interval.source)
                    .and_then(|articulations| articulations.get(&interval.name))
                    .copied()
            };
            let previous_control = previous.copied().and_then(control_of);
            let next_control = next.copied().and_then(control_of);
            let next_is_key_switch =
                matches!(next_control, Some(ArticulationControl::KeySwitch { .. }));
            let lead = if interval.start > q(1, 32) {
                &interval.start - q(1, 32)
            } else {
                q(0, 1)
            };
            let press = preceding.map_or_else(
                || lead.clone(),
                |preceding| std::cmp::max(lead.clone(), preceding.end.clone()),
            );
            match control {
                ArticulationControl::KeySwitch {
                    note,
                    mode: KeySwitchMode::Hold,
                } => {
                    let same_hold = |control: Option<ArticulationControl>| {
                        matches!(
                            control,
                            Some(ArticulationControl::KeySwitch {
                                note: previous_note,
                                mode: KeySwitchMode::Hold,
                            }) if previous_note == note
                        )
                    };
                    if !same_hold(previous_control) {
                        controls.push(make(
                            &interval.source,
                            &press,
                            PerformanceControlKind::KeySwitch {
                                note,
                                mode: KeySwitchMode::Hold,
                                down: true,
                            },
                            &interval.path,
                            &interval.position,
                            3,
                        )?);
                    }
                    if !same_hold(next_control) {
                        controls.push(make(
                            &interval.source,
                            &interval.end,
                            PerformanceControlKind::KeySwitch {
                                note,
                                mode: KeySwitchMode::Hold,
                                down: false,
                            },
                            &interval.path,
                            &interval.position,
                            0,
                        )?);
                    }
                }
                ArticulationControl::KeySwitch {
                    note,
                    mode: KeySwitchMode::Latch,
                } => {
                    let same_latch = |control: Option<ArticulationControl>| {
                        matches!(
                            control,
                            Some(ArticulationControl::KeySwitch {
                                note: previous_note,
                                mode: KeySwitchMode::Latch,
                            }) if previous_note == note
                        )
                    };
                    if !same_latch(previous_control) {
                        controls.push(make(
                            &interval.source,
                            &press,
                            PerformanceControlKind::KeySwitch {
                                note,
                                mode: KeySwitchMode::Latch,
                                down: true,
                            },
                            &interval.path,
                            &interval.position,
                            3,
                        )?);
                    }
                    if !next_is_key_switch && interval.end < *end {
                        let default = self.controls.articulations[&interval.source]
                            .get("default")
                            .copied();
                        let Some(ArticulationControl::KeySwitch {
                            note,
                            mode: KeySwitchMode::Latch,
                        }) = default
                        else {
                            return Err(Error::new(
                                &interval.path,
                                "latch articulation requires a default key switch",
                            ));
                        };
                        // Restore the latch default before a new selection at the same tick.
                        controls.push(make(
                            &interval.source,
                            &interval.end,
                            PerformanceControlKind::KeySwitch {
                                note,
                                mode: KeySwitchMode::Latch,
                                down: true,
                            },
                            &interval.path,
                            &interval.position,
                            2,
                        )?);
                    }
                }
                ArticulationControl::Controller {
                    number,
                    value,
                    reset,
                } => {
                    controls.push(make(
                        &interval.source,
                        &interval.start,
                        PerformanceControlKind::ControlChange { number, value },
                        &interval.path,
                        &interval.position,
                        2,
                    )?);
                    let adjacent_same = matches!(
                        next_control,
                        Some(ArticulationControl::Controller {
                            number: next_number,
                            ..
                        }) if next_number == number
                    );
                    if !adjacent_same {
                        controls.push(make(
                            &interval.source,
                            &interval.end,
                            PerformanceControlKind::ControlChange {
                                number,
                                value: reset,
                            },
                            &interval.path,
                            &interval.position,
                            1,
                        )?);
                    }
                }
            }
        }
        let mut cc_controls = Vec::new();
        for event in &self.midi_controllers {
            let mut previous = None;
            for (at, value, terminal) in ramp_points(
                &event.at,
                &event.duration,
                f32::from(event.from),
                f32::from(event.to),
            ) {
                let value = value
                    .round()
                    .clamp(0.0, 127.0)
                    .to_u8()
                    .expect("rounded cc value is in range");
                if terminal || previous != Some(value) {
                    let mut control = make(
                        &event.source,
                        &at,
                        PerformanceControlKind::ControlChange {
                            number: event.number,
                            value,
                        },
                        &event.path,
                        &event.position,
                        2,
                    )?;
                    control.spelling = event.token.spelling.clone();
                    control.token_offset = event.token.token_offset;
                    cc_controls.push((terminal, control));
                    previous = Some(value);
                }
            }
            if cc_controls.len() > 1_000_000 {
                return Err(located_error(
                    &event.path,
                    &event.token,
                    Some(&event.position),
                    "expanded score exceeds one million events",
                ));
            }
        }
        cc_controls.sort_by_key(|(terminal, control)| (control.tick, !*terminal));
        controls.extend(cc_controls.into_iter().map(|(_, control)| control));
        controls.sort_by(|left, right| {
            (left.tick, left.sort_order, left.source.as_str()).cmp(&(
                right.tick,
                right.sort_order,
                right.source.as_str(),
            ))
        });
        Ok(controls)
    }

    fn transform(&mut self, s: &Section, v: &Value, path: &str) -> Result<()> {
        let kind = text_field(v, "kind", path)?;
        let section_end = &s.start + &s.length;
        if kind == "dynamics" {
            let id = text_field(v, "instrument", path)?.to_owned();
            let begin = &s.start + Self::position(s, required(v, "at", path)?, path, false)?;
            let end = &begin + Self::duration(v, path)?;
            if end > section_end {
                return Err(Error::new(path, "dynamics exceeds section"));
            }
            self.dynamics.push((
                id,
                begin,
                end,
                integer(required(v, "from", path)?, path)?,
                integer(required(v, "to", path)?, path)?,
                path.into(),
            ));
            return Ok(());
        }
        let begin = &s.start + Self::position(s, required(v, "at", path)?, path, false)?;
        let end = &begin + Self::duration(v, path)?;
        if end > section_end {
            return Err(Error::new(path, "silence exceeds section"));
        }
        let except = if let Some(v) = v.get("except_instruments") {
            array(v, path)?
                .iter()
                .map(|v| string(v, path).map(str::to_owned))
                .collect::<Result<Vec<_>>>()?
        } else {
            Vec::new()
        };
        for id in &except {
            self.instrument(id)?;
        }
        self.events.retain_mut(|e| {
            if !matches!(e.kind, EventKind::Ready(MusicalEvent::Note { .. }))
                || &e.at + &e.duration <= s.start
                || e.at >= section_end
            {
                return true;
            }
            if !except.contains(&e.id) {
                if e.at >= begin && e.at < end {
                    return false;
                }
                if e.at < begin && &e.at + &e.duration > begin {
                    e.duration = &begin - &e.at;
                }
            }
            true
        });
        Ok(())
    }
}

fn slice_range(v: &Value, path: &str, length: &Quarter) -> Result<(Quarter, Quarter)> {
    let mut start = q(0, 1);
    let mut end = length.clone();
    if let Some(slice) = v.get("slice_steps") {
        start = q(optional_int(slice, "start", 1, path)? - 1, 4);
        end = &start + q(optional_int(slice, "count", 0, path)?, 4);
        if start < q(0, 1) || end <= start || end > *length {
            return Err(Error::new(path, "invalid slice_steps range"));
        }
    }
    Ok((start, end))
}

fn contextualize_phrase_error(
    mut error: Error,
    section: &Section,
    offset: &Quarter,
    slice_start: &Quarter,
) -> Error {
    if let Some(position) = error.take_score_position() {
        let position = offset + position - slice_start;
        let (bar, step) = section_bar_step(section, &position);
        error = error.with_score_context(&section.name, section.occurrence, bar, step);
    }
    error
}

fn section_bar_step(section: &Section, position: &Quarter) -> (usize, String) {
    let mut start = q(0, 1);
    for (index, length) in section.bars.iter().enumerate() {
        let end = &start + length;
        if position < &end || index + 1 == section.bars.len() {
            let mut elapsed = position - &start;
            if elapsed < q(0, 1) {
                elapsed = q(0, 1);
            } else if elapsed > *length {
                elapsed = length.clone();
            }
            return (index + 1, (elapsed * q(4, 1) + q(1, 1)).to_string());
        }
        start = end;
    }
    (1, "1".to_owned())
}

fn time_cells(
    cells: Vec<syntax::GridCell>,
    swing: Option<&super::time::Swing>,
    length: &Quarter,
) -> Vec<(Quarter, Quarter, String)> {
    time_cells_with_offsets(cells, swing, length)
        .into_iter()
        .map(|(at, duration, token, _)| (at, duration, token))
        .collect()
}

fn time_cells_with_offsets(
    cells: Vec<syntax::GridCell>,
    swing: Option<&super::time::Swing>,
    length: &Quarter,
) -> Vec<(Quarter, Quarter, String, usize)> {
    cells
        .into_iter()
        .map(|cell| {
            let start = cell.at;
            let end = &start + &cell.duration;
            let (at, end) = if let Some(swing) = swing {
                if let Some((group, duration)) = &cell.tuplet {
                    let a = swing.warp(group, length);
                    let b = swing.warp(&(group + duration), length);
                    let map = |t: &Quarter| &a + (t - group) / duration * (&b - &a);
                    (map(&start), map(&end))
                } else {
                    (swing.warp(&start, length), swing.warp(&end, length))
                }
            } else {
                (start, end)
            };
            (at.clone(), end - at, cell.token, cell.token_offset)
        })
        .collect()
}

fn bar_range(v: &Value, length: usize, path: &str) -> Result<(usize, usize)> {
    let range = array(v, path)?;
    if range.len() != 2 {
        return Err(Error::new(path, "expected [start,end] bar range"));
    }
    let a = bar_number(&range[0], length, path)?;
    let b = bar_number(&range[1], length, path)?;
    if a > b {
        return Err(Error::new(path, "bar range is reversed"));
    }
    Ok((a, b))
}
fn bar_number(v: &Value, length: usize, path: &str) -> Result<usize> {
    if v == "last" {
        return Ok(length);
    }
    let n =
        usize::try_from(integer(v, path)?).map_err(|_| Error::new(path, "bar must be positive"))?;
    if n == 0 || n > length {
        return Err(Error::new(path, "bar is outside section"));
    }
    Ok(n)
}
/// Returns bar `bar` (0-based) of a bar pattern: one bar string that every
/// bar repeats, or a list of N bar strings that repeats as an N-bar phrase.
fn phrase_bar<'a>(value: &'a Value, bar: usize, bars: usize, path: &str) -> Result<&'a str> {
    let Some(list) = value.as_array() else {
        return string(value, path);
    };
    if list.is_empty() || !bars.is_multiple_of(list.len()) {
        return Err(Error::new(
            path,
            "section bars must be a multiple of the phrase length",
        ));
    }
    string(&list[bar % list.len()], path)
}

fn condition(v: &Value, bar: usize, length: usize, path: &str) -> Result<bool> {
    let map = object(v, path)?;
    if map.len() != 1 {
        return Err(Error::new(
            path,
            "override requires exactly one bar condition",
        ));
    }
    if let Some(odd) = v.get("odd") {
        if odd != &Value::Bool(true) {
            return Err(Error::new(path, "odd must be true"));
        }
        return Ok(bar % 2 == 1);
    }
    if let Some(even) = v.get("even") {
        if even != &Value::Bool(true) {
            return Err(Error::new(path, "even must be true"));
        }
        return Ok(bar.is_multiple_of(2));
    }
    if let Some(every) = v.get("every") {
        let n = integer(every, path)?;
        if n <= 0 {
            return Err(Error::new(path, "every must be positive"));
        }
        return Ok(bar.is_multiple_of(
            usize::try_from(n).map_err(|_| Error::new(path, "bar condition is too large"))?,
        ));
    }
    let bars = array(required(v, "bars", path)?, path)?;
    if bars.is_empty() {
        return Err(Error::new(path, "bars must not be empty"));
    }
    let selected = bars
        .iter()
        .map(|v| bar_number(v, length, path))
        .collect::<Result<Vec<_>>>()?;
    Ok(selected.contains(&bar))
}

fn quarter_ramp_value(start: &Quarter, end: &Quarter, at: &Quarter, from: f32, to: f32) -> f32 {
    if at == start {
        return from;
    }
    if at == end {
        return to;
    }
    let ratio = ((at - start) / (end - start))
        .to_f64()
        .expect("ramp interpolation ratio is between zero and one");
    super::ramp_value(from, to, ratio)
}

fn ramp_points(
    start: &Quarter,
    duration: &Quarter,
    from: f32,
    to: f32,
) -> Vec<(Quarter, f32, bool)> {
    let end = start + duration;
    if *duration <= q(0, 1) {
        return vec![(start.clone(), from, false)];
    }
    let mut points = Vec::new();
    let mut at = start.clone();
    loop {
        let ramp_end = at == end;
        points.push((
            at.clone(),
            quarter_ramp_value(start, &end, &at, from, to),
            ramp_end,
        ));
        if ramp_end {
            return points;
        }
        at = (at + q(1, 64)).min(end.clone());
    }
}

fn signed_int(v: &Value, key: &str, default: i64, path: &str) -> Result<i32> {
    let value = optional_int(v, key, default, path)?;
    i32::try_from(value).map_err(|_| {
        Error::new(
            format!("{path}.{key}"),
            "integer is outside the signed 32-bit range",
        )
    })
}

struct Point<'a> {
    event: &'a Event,
    at: Quarter,
    duration: Quarter,
    kind: MusicalEvent,
    ramp_end: bool,
}

fn event_points(event: &Event) -> Vec<Point<'_>> {
    match &event.kind {
        EventKind::Ready(kind) => vec![Point {
            event,
            at: event.at.clone(),
            duration: event.duration.clone(),
            kind: kind.clone(),
            ramp_end: false,
        }],
        EventKind::Ramp(target, from, to) => ramp_points(&event.at, &event.duration, *from, *to)
            .into_iter()
            .map(|(at, value, ramp_end)| Point {
                event,
                at,
                duration: q(0, 1),
                kind: target.event(value),
                ramp_end,
            })
            .collect(),
    }
}

fn declared_lanes(
    events: &[Event],
    timeline: &PerformanceEvents,
    doc: &Value,
    controls: &ControlSources,
) -> Result<Vec<ScoreLane>> {
    let mut lanes: Vec<ScoreLane> = Vec::new();
    for event in events {
        if lanes.iter().any(|lane| lane.id == event.id) {
            continue;
        }
        let gain_db = if controls.kits.contains(&event.id) {
            0.0
        } else {
            match doc["instruments"].get(&event.id) {
                Some(instrument) => optional_number(
                    instrument,
                    "gain_db",
                    0.0,
                    &format!("instruments.{}", event.id),
                )?,
                None => 0.0,
            }
        };
        lanes.push(ScoreLane {
            id: event.id.clone(),
            gain_db,
            pattern: timeline.clone(),
            sources: Vec::new(),
        });
    }
    Ok(lanes)
}

fn compile_lanes(
    events: &[Event],
    timeline: &PerformanceEvents,
    end: &Quarter,
    doc: &Value,
    controls: &ControlSources,
) -> Result<Vec<ScoreLane>> {
    let mut lanes = declared_lanes(events, timeline, doc, controls)?;
    let mut points = Vec::new();
    for event in events {
        if event.at < q(0, 1)
            || &event.at + &event.duration > *end
            || (event.at == *end && event.duration > q(0, 1))
        {
            return Err(located_error(
                &event.source,
                &event.token,
                None,
                "event must fit within the score timeline",
            ));
        }
        points.extend(event_points(event));
        if points.len() > 1_000_000 {
            return Err(located_error(
                &event.source,
                &event.token,
                None,
                "expanded score exceeds one million events",
            ));
        }
    }
    points.sort_by(|a, b| a.at.cmp(&b.at).then_with(|| b.ramp_end.cmp(&a.ramp_end)));
    for Point {
        event,
        at,
        duration,
        mut kind,
        ..
    } in points
    {
        if let MusicalEvent::Note { velocity, .. } = &mut kind {
            *velocity = u8::try_from(event.velocity)
                .ok()
                .filter(|value| *value > 0 && *value <= 127)
                .ok_or_else(|| {
                    located_error(
                        &event.source,
                        &event.token,
                        None,
                        "final velocity must be 1..127",
                    )
                })?;
        }
        let start_tick = tick(&at, timeline.ticks_per_beat)?;
        match &mut kind {
            MusicalEvent::Note {
                tick: event_tick,
                duration_ticks,
                ..
            }
            | MusicalEvent::ParameterRamp {
                tick: event_tick,
                duration_ticks,
                ..
            } => {
                *event_tick = start_tick;
                *duration_ticks = tick(&duration, timeline.ticks_per_beat)?;
            }
            MusicalEvent::SustainPedal { tick, .. }
            | MusicalEvent::PitchBend { tick, .. }
            | MusicalEvent::ModWheel { tick, .. }
            | MusicalEvent::Aftertouch { tick, .. }
            | MusicalEvent::ParameterChange { tick, .. } => *tick = start_tick,
        }
        let lane = lanes
            .iter_mut()
            .find(|lane| lane.id == event.id)
            .expect("every event has a declared lane");
        lane.pattern.events.push(kind);
        lane.sources.push(super::EventSource {
            path: event.source.clone(),
            trigger: event.trigger,
            spelling: event.token.spelling.clone(),
            token_offset: event.token.token_offset,
            source_bar: event.source_bar,
            tick: start_tick,
            at_quarters: at.to_string(),
            duration_quarters: duration.to_string(),
            line: 0,
            column: 0,
            section: String::new(),
            bar: 0,
            step: String::new(),
            occurrence: 0,
        });
    }
    Ok(lanes)
}

type FormTimeline = (
    Vec<Section>,
    Quarter,
    Vec<(Quarter, f64)>,
    Vec<(Quarter, (u8, u8))>,
);
#[allow(clippy::too_many_lines)]
fn resolve_form(doc: &Value, mut bpm: f64, mut meter: (u8, u8)) -> Result<FormTimeline> {
    let mut sections = Vec::new();
    let mut occurrences = BTreeMap::<String, usize>::new();
    let mut start = q(0, 1);
    let mut tempos = vec![(q(0, 1), bpm)];
    let mut meters = vec![(q(0, 1), meter)];
    let form = array(&doc["form"], "form")?;
    if form.is_empty() {
        return Err(Error::new("form", "form must not be empty"));
    }
    for (i, entry) in form.iter().enumerate() {
        let path = format!("form[{i}]");
        let name = text_field(entry, "section", &path)?;
        let value = resolve::inherit(
            &doc["sections"],
            name,
            false,
            &format!("sections.{name}"),
            doc.get("drums"),
        )?;
        let count = integer(required(entry, "bars", &path)?, &format!("{path}.bars"))?;
        if !(1..=100_000).contains(&count) {
            return Err(Error::new(&path, "bars must be 1..100000"));
        }
        if let Some(v) = entry.get("bpm") {
            bpm = number(v, &format!("{path}.bpm"))?;
            if bpm <= 0.0 {
                return Err(Error::new(&path, "expected positive BPM"));
            }
            if i == 0 {
                tempos[0].1 = bpm;
            } else {
                tempos.push((start.clone(), bpm));
            }
        }
        if let Some(v) = entry.get("meter") {
            meter = syntax::meter(string(v, &path)?).map_err(|e| e.at(&path))?;
            if i == 0 {
                meters[0].1 = meter;
            } else {
                meters.push((start.clone(), meter));
            }
        }
        let bar_length = q(i64::from(meter.0) * 4, i64::from(meter.1));
        let mut bars = vec![bar_length.clone(); usize::try_from(count).expect("positive count")];
        if let Some(last) = entry.get("last_bar_quarters") {
            let length = rational(last, &format!("{path}.last_bar_quarters"))?;
            if length <= q(0, 1) || length >= bar_length {
                return Err(Error::new(
                    &path,
                    "last_bar_quarters must be positive and shorter than a complete bar",
                ));
            }
            *bars.last_mut().expect("bars") = length;
        }
        let length: Quarter = bars.iter().cloned().sum();
        let tonic_name = text_field(entry, "tonic", &path)?.to_owned();
        let tonic = syntax::tonic(&tonic_name).map_err(|e| e.at(&format!("{path}.tonic")))?;
        let scale = entry
            .get("scale")
            .map(|_| text_field(entry, "scale", &path))
            .transpose()?
            .map(str::to_owned);
        if let Some(scale) = &scale
            && super::syntax::degrees(scale).is_none()
        {
            return Err(Error::new(
                format!("{path}.scale"),
                "unknown built-in scale",
            ));
        }
        let occurrence = occurrences.entry(name.to_owned()).or_default();
        *occurrence += 1;
        sections.push(Section {
            swing: entry
                .get("swing")
                .or_else(|| doc["meta"].get("swing"))
                .map(|value| super::time::Swing::parse(value, &format!("{path}.swing")))
                .transpose()?,
            name: name.into(),
            occurrence: *occurrence,
            value,
            start: start.clone(),
            length: length.clone(),
            bars,
            meter,
            tonic,
            scale,
            tonic_name,
        });
        start += length;
    }
    Ok((sections, start, tempos, meters))
}

fn compile_timeline(
    meta: &Value,
    builder: &Builder<'_>,
    sections: &[Section],
    start: &Quarter,
    tempos: &[(Quarter, f64)],
    meters: &[(Quarter, (u8, u8))],
    additional_times: &[Quarter],
) -> Result<PerformanceEvents> {
    let mut denominators = vec![start];
    denominators.extend(additional_times);
    for event in &builder.events {
        denominators.extend([&event.at, &event.duration]);
    }
    for (t, _) in tempos {
        denominators.push(t);
    }
    for (t, _) in meters {
        denominators.push(t);
    }
    for section in sections {
        denominators.extend([&section.start, &section.length]);
        denominators.extend(section.bars.iter());
    }
    for (t, _, _, _) in &builder.harmony {
        denominators.push(t);
    }
    let control_lead = q(1, 32);
    let control_step = q(1, 64);
    if !builder.articulation_intervals.is_empty() {
        denominators.push(&control_lead);
    }
    if !builder.midi_controllers.is_empty()
        || builder
            .events
            .iter()
            .any(|event| matches!(event.kind, EventKind::Ramp(..)))
    {
        denominators.push(&control_step);
    }
    for interval in &builder.articulation_intervals {
        denominators.extend([&interval.start, &interval.end]);
    }
    for event in &builder.midi_controllers {
        denominators.extend([&event.at, &event.duration]);
    }
    let resolution = ppq(denominators)?;
    let length_ticks = tick(start, resolution)?;
    let tempo_changes: Vec<_> = tempos
        .iter()
        .map(|(at, bpm)| {
            Ok(TempoChange {
                tick: tick(at, resolution)?,
                bpm: *bpm,
            })
        })
        .collect::<Result<_>>()?;
    let time_signature_changes: Vec<_> = meters
        .iter()
        .map(|(at, (n, d))| {
            Ok(MeterChange {
                tick: tick(at, resolution)?,
                numerator: *n,
                denominator: *d,
            })
        })
        .collect::<Result<_>>()?;
    Ok(PerformanceEvents {
        name: Some(text_field(meta, "title", "meta")?.into()),
        ticks_per_beat: resolution,
        length_ticks,
        tempo_changes,
        time_signature_changes,
        events: Vec::new(),
    })
}

fn inspect_sections(
    sections: &[Section],
    harmony: &[(Quarter, Option<syntax::Chord>, i32, Quarter)],
    timeline: &PerformanceEvents,
) -> Result<Vec<Occurrence>> {
    let resolution = timeline.ticks_per_beat;
    sections
        .iter()
        .map(|s| {
            let start_tick = tick(&s.start, resolution)?;
            let mut bar_start_ticks = Vec::with_capacity(s.bars.len());
            let mut bar_end_ticks = Vec::with_capacity(s.bars.len());
            let mut cursor = s.start.clone();
            for length in &s.bars {
                bar_start_ticks.push(tick(&cursor, resolution)?);
                cursor += length;
                bar_end_ticks.push(tick(&cursor, resolution)?);
            }
            Ok(Occurrence {
                section: s.name.clone(),
                bars: s.bars.len(),
                tonic: s.tonic_name.clone(),
                scale: s.scale.clone(),
                start_tick,
                end_tick: tick(&(&s.start + &s.length), resolution)?,
                bpm: timeline
                    .tempo_changes
                    .iter()
                    .rev()
                    .find(|t| t.tick <= start_tick)
                    .expect("initial tempo")
                    .bpm,
                meter: format!("{}/{}", s.meter.0, s.meter.1),
                chords: harmony
                    .iter()
                    .filter(|(_, _, _, at)| at >= &s.start && at < &(&s.start + &s.length))
                    .map(|(at, chord, _, _)| {
                        Ok(super::ChordChange {
                            tick: tick(at, resolution)?,
                            chord: chord
                                .as_ref()
                                .map_or_else(|| "NC".into(), |c| c.spelling.clone()),
                        })
                    })
                    .collect::<Result<_>>()?,
                bar_start_ticks,
                bar_end_ticks,
            })
        })
        .collect::<Result<_>>()
}

fn transposed(note: i32, semitones: i32, path: &str) -> Result<i32> {
    note.checked_add(semitones)
        .ok_or_else(|| Error::new(path, "transposed note is outside the MIDI range"))
}

fn articulation_velocity(
    accent: bool,
    staccato: bool,
    tenuto: bool,
    settings: &Value,
    path: &str,
) -> Result<i64> {
    let mut sum = 0;
    for (active, name, default) in [
        (accent, "accent", 16),
        (staccato, "staccato", 0),
        (tenuto, "tenuto", 0),
    ] {
        if active {
            sum += optional_int(&settings[name], "velocity", default, path)?;
        }
    }
    Ok(sum)
}

fn overlaps(a_start: &Quarter, a_end: &Quarter, b_start: &Quarter, b_end: &Quarter) -> bool {
    a_start == b_start || (a_start < b_end && b_start < a_end)
}

fn located_error(
    path: &str,
    token: &SourceToken,
    position: Option<&ControlPosition>,
    message: &str,
) -> Error {
    let error = Error::new(path, message);
    let error = if let (Some(offset), Some(token)) = (token.token_offset, token.spelling.as_deref())
    {
        error.with_token_location(path, offset, token)
    } else {
        error
    };
    if let Some(position) = position {
        error.with_score_context(
            &position.section,
            position.occurrence,
            position.bar,
            position.step.clone(),
        )
    } else {
        error
    }
}

fn warp_section(at: &Quarter, s: &Section, swing: Option<&super::time::Swing>) -> Quarter {
    let Some(swing) = swing else {
        return at.clone();
    };
    let regular = q(i64::from(s.meter.0) * 4, i64::from(s.meter.1));
    let mut begin = q(0, 1);
    if at < &begin {
        let bar = (at / &regular).floor() * &regular;
        return &bar + swing.warp(&(at - &bar), &regular);
    }
    for length in &s.bars {
        if at < &(&begin + length) {
            return &begin + swing.warp(&(at - &begin), length);
        }
        begin += length;
    }
    let bar = &begin + ((at - &begin) / &regular).floor() * &regular;
    &bar + swing.warp(&(at - &bar), &regular)
}

fn position_offset(at: &Value, path: &str) -> Result<Quarter> {
    if let Some(v) = at.get("offset_quarters") {
        rational(v, path)
    } else {
        Ok(q(optional_int(at, "step", 1, path)? - 1, 4))
    }
}

fn musical_position(
    sections: &[Section],
    at: &Value,
    path: &str,
    allow_end: bool,
) -> Result<Quarter> {
    let offset = position_offset(at, path)?;
    if let Some(section_value) = at.get("section") {
        let name = string(section_value, path)?;
        let occurrence = optional_int(at, "occurrence", 1, path)?;
        if occurrence < 1 {
            return Err(Error::new(path, "occurrence must be positive"));
        }
        let section = sections
            .iter()
            .filter(|s| s.name == name)
            .nth(usize::try_from(occurrence).expect("positive occurrence") - 1)
            .ok_or_else(|| Error::new(path, format!("undefined section occurrence {name}")))?;
        let bar = bar_number(required(at, "bar", path)?, section.bars.len(), path)?;
        let bar_length = &section.bars[bar - 1];
        if offset < q(0, 1)
            || offset > *bar_length
            || (offset == *bar_length && !(allow_end && bar == section.bars.len()))
        {
            return Err(Error::new(
                path,
                "step or offset must be within the selected bar",
            ));
        }
        return Ok(&section.start
            + section.bars[..bar - 1].iter().cloned().sum::<Quarter>()
            + offset);
    }
    let total: usize = sections.iter().map(|s| s.bars.len()).sum();
    let bar = bar_number(required(at, "bar", path)?, total, path)?;
    let mut remaining = bar;
    let mut base = q(0, 1);
    for section in sections {
        if remaining > section.bars.len() {
            remaining -= section.bars.len();
            base += &section.length;
            continue;
        }
        let bar_length = &section.bars[remaining - 1];
        if offset < q(0, 1)
            || offset > *bar_length
            || (offset == *bar_length && !(allow_end && bar == total))
        {
            return Err(Error::new(
                path,
                "step or offset must be within the selected bar",
            ));
        }
        return Ok(&base
            + section.bars[..remaining - 1]
                .iter()
                .cloned()
                .sum::<Quarter>()
            + offset);
    }
    Err(Error::new(path, "bar is outside the score"))
}

fn expand_tempos(
    doc: &Value,
    sections: &[Section],
    tempos: &mut Vec<(Quarter, f64)>,
    end: &Quarter,
) -> Result<()> {
    let mut ramps = Vec::new();
    if let Some(changes) = doc.get("time_changes") {
        for (index, value) in array(changes, "time_changes")?.iter().enumerate() {
            let path = format!("time_changes[{index}]");
            let at = musical_position(sections, required(value, "at", &path)?, &path, false)?;
            let bpm = number(required(value, "bpm", &path)?, &path)?;
            if at < q(0, 1)
                || at >= *end
                || bpm <= 0.0
                || tempos.iter().any(|(t, _)| t == &at)
                || ramps.iter().any(|(t, _, _, _)| t == &at)
            {
                return Err(Error::new(
                    path,
                    "tempo change must be unique, positive, and within the score",
                ));
            }
            if let Some(over) = value.get("over_quarters") {
                let over = rational(over, &path)?;
                if over <= q(0, 1) || !(&over * q(4, 1)).is_integer() || &at + &over > *end {
                    return Err(Error::new(
                        path,
                        "tempo ramp requires a positive multiple of 1/4 within score",
                    ));
                }
                ramps.push((at, over, bpm, path));
            } else {
                tempos.push((at, bpm));
            }
        }
    }
    ramps.sort_by(|a, b| a.0.cmp(&b.0));
    for (at, over, _, path) in &ramps {
        let finish = at + over;
        if tempos.iter().any(|(t, _)| t > at && t < &finish)
            || ramps.iter().any(|(t, _, _, _)| t > at && t < &finish)
        {
            return Err(Error::new(path, "tempo change overlaps tempo ramp"));
        }
    }
    for (at, over, bpm, path) in ramps {
        tempos.sort_by(|a, b| a.0.cmp(&b.0));
        let from = tempos
            .iter()
            .rev()
            .find(|(t, _)| t < &at)
            .expect("initial tempo")
            .1;
        let count = (&over * q(4, 1))
            .to_u32()
            .filter(|n| *n <= 1_000_000)
            .ok_or_else(|| Error::new(path, "too many tempo steps"))?;
        for k in 0..count {
            tempos.push((
                &at + q(i64::from(k), 4),
                from + (bpm - from) * (f64::from(k + 1) / f64::from(count)),
            ));
        }
    }
    tempos.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(())
}
