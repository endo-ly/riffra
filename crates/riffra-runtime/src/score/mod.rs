pub(crate) mod emit;
pub(crate) mod events;
mod lower;
mod parse;
pub(super) mod production;
mod resolve;
pub(crate) mod scale;
pub(crate) mod spec;
pub(super) mod syntax;
pub(crate) mod time;

use std::collections::BTreeMap;

use num_traits::ToPrimitive;
use riffra_core::KeySwitchMode;
use serde::Serialize;
use serde_json::Value;

use events::{MeterChange, MusicalEvent, PerformanceEvents, TempoChange};
use time::q;

type Result<T> = std::result::Result<T, Error>;

/// A known Score extension that Riffra does not execute yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Extension {
    Lyrics,
    LineLyrics,
    Breath,
    VoiceDynamics,
    VoiceStyle,
}

impl Extension {
    const fn label(self) -> &'static str {
        match self {
            Self::Lyrics => "lyrics",
            Self::LineLyrics => "line lyrics",
            Self::Breath => "breath event",
            Self::VoiceDynamics => "voice dynamics event",
            Self::VoiceStyle => "voice style event",
        }
    }

    fn event(kind: &str) -> Option<Self> {
        match kind {
            "breath" => Some(Self::Breath),
            "voice_dynamics" => Some(Self::VoiceDynamics),
            "voice_style" => Some(Self::VoiceStyle),
            _ => None,
        }
    }
}

#[derive(Debug, Default)]
struct ErrorContext {
    token_location: Option<(usize, String)>,
    score_position: Option<time::Quarter>,
    section: Option<String>,
    occurrence: Option<usize>,
    bar: Option<usize>,
    step: Option<String>,
    source_bar: Option<usize>,
}

/// A score parsing or expansion error with its resolved source details.
#[derive(Debug, thiserror::Error)]
#[error("{path}: {message}")]
pub(crate) struct Error {
    pub(crate) path: String,
    pub(crate) message: String,
    pub(crate) detail: Box<Value>,
    line: usize,
    column: usize,
    actual: Option<Box<Value>>,
    context: Option<Box<ErrorContext>>,
    kind: Option<&'static str>,
}

impl Error {
    fn new(path: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            detail: Box::new(Value::Null),
            path: path.into(),
            message: message.into(),
            line: 0,
            column: 0,
            actual: None,
            context: None,
            kind: None,
        }
    }
    fn not_implemented(path: &str, extension: Extension) -> Self {
        let mut error = Self::new(
            path,
            format!("{} is not implemented by Riffra", extension.label()),
        );
        error.kind = Some("notImplemented");
        error
    }
    fn at(mut self, path: &str) -> Self {
        if self.path.is_empty() {
            self.path = path.into();
        }
        self
    }
    fn with_token_location(mut self, path: &str, offset: usize, token: &str) -> Self {
        self = self.at(path);
        self.context.get_or_insert_with(Box::default).token_location =
            Some((offset, token.to_owned()));
        self
    }
    fn with_score_position(mut self, position: time::Quarter, source_bar: Option<usize>) -> Self {
        let context = self.context.get_or_insert_with(Box::default);
        context.score_position = Some(position);
        context.source_bar = source_bar;
        self
    }
    fn with_score_context(
        mut self,
        section: &str,
        occurrence: usize,
        bar: usize,
        step: String,
    ) -> Self {
        let context = self.context.get_or_insert_with(Box::default);
        context.section = Some(section.to_owned());
        context.occurrence = Some(occurrence);
        context.bar = Some(bar);
        context.step = Some(step);
        context.score_position = None;
        self
    }
    fn take_score_position(&mut self) -> Option<time::Quarter> {
        self.context
            .as_mut()
            .and_then(|context| context.score_position.take())
    }
    fn locate(mut self, source: &Source) -> Self {
        if let Some((offset, token)) = self
            .context
            .as_deref()
            .and_then(|context| context.token_location.as_ref())
            && let Some((line, column)) = source.token_location(&self.path, *offset, token)
        {
            self.line = line;
            self.column = column;
        }
        if self.line == 0 {
            let mut path = self.path.as_str();
            loop {
                if let Some(&(line, column)) = source.positions.get(path) {
                    self.line = line;
                    self.column = column;
                    break;
                }
                let Some(index) = path.rfind(['.', '[']) else {
                    break;
                };
                path = &path[..index];
            }
        }
        let token = self
            .context
            .as_deref()
            .and_then(|context| context.token_location.as_ref())
            .map(|(_, token)| Box::new(Value::String(token.clone())));
        self.actual = self
            .actual
            .or(token)
            .or_else(|| source.values.get(&self.path).cloned().map(Box::new));
        let mut path_context = self.path.as_str();
        let mut bar = self
            .context
            .as_deref()
            .and_then(|context| context.bar)
            .map(Value::from);
        let mut step = self
            .context
            .as_deref()
            .and_then(|context| context.step.clone())
            .map(Value::from);
        loop {
            if bar.is_some() {
                break;
            }
            if let Some(value) = source.values.get(&format!("{path_context}.at.bar")) {
                bar = Some(value.clone());
                step = source
                    .values
                    .get(&format!("{path_context}.at.step"))
                    .cloned();
                break;
            }
            let Some(index) = path_context.rfind(['.', '[']) else {
                break;
            };
            path_context = &path_context[..index];
        }
        let section = self
            .context
            .as_deref()
            .and_then(|context| context.section.clone())
            .or_else(|| {
                self.path
                    .strip_prefix("sections.")
                    .and_then(|s| s.split('.').next())
                    .map(str::to_owned)
            });
        let source_bar = self
            .context
            .as_deref()
            .and_then(|context| context.source_bar);
        let occurrence = self
            .context
            .as_deref()
            .and_then(|context| context.occurrence);
        let mut detail = serde_json::json!({"source_type":"score","path":self.path,"source_bar":source_bar,"bar":bar,"step":step,"line":self.line,"column":self.column,"actual":self.actual,"expected":self.message,"section":section,"occurrence":occurrence});
        if let Some(kind) = self.kind {
            detail["kind"] = Value::String(kind.into());
        }
        self.detail = Box::new(detail);
        self
    }
}

#[derive(Debug, Clone, Default)]
struct Source {
    text: String,
    positions: BTreeMap<String, (usize, usize)>,
    indices: BTreeMap<String, usize>,
    values: BTreeMap<String, Value>,
}

impl Source {
    fn sorted_indices(&self) -> Vec<usize> {
        let mut sorted: Vec<usize> = self.indices.values().copied().collect();
        sorted.sort_unstable();
        sorted.dedup();
        sorted
    }

    fn token_location(&self, path: &str, offset: usize, token: &str) -> Option<(usize, usize)> {
        let sorted = self.sorted_indices();
        self.token_location_with_indices(path, offset, token, &sorted)
    }

    fn token_location_with_indices(
        &self,
        path: &str,
        offset: usize,
        token: &str,
        sorted_indices: &[usize],
    ) -> Option<(usize, usize)> {
        let value = self.values.get(path)?.as_str()?;
        let start = *self.indices.get(path)?;
        let next = sorted_indices.partition_point(|&index| index <= start);
        let end = sorted_indices.get(next).copied().unwrap_or(self.text.len());
        let prefix = value.get(..offset)?;
        let occurrence = prefix.match_indices(token).count();
        let raw = self.text.get(start..end)?;
        let raw_offset = raw.match_indices(token).nth(occurrence)?.0;
        let source_prefix = self.text.get(..start + raw_offset)?;
        let line = source_prefix.bytes().filter(|byte| *byte == b'\n').count() + 1;
        let column = source_prefix
            .rsplit('\n')
            .next()?
            .trim_end_matches('\r')
            .chars()
            .count()
            + 1;
        Some((line, column))
    }
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct Occurrence {
    pub(crate) section: String,
    pub(crate) bars: usize,
    pub(crate) tonic: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) scale: Option<String>,
    pub(crate) start_tick: u64,
    pub(crate) end_tick: u64,
    pub(crate) bpm: f64,
    pub(crate) meter: String,
    pub(crate) chords: Vec<ChordChange>,
    pub(crate) bar_start_ticks: Vec<u64>,
    pub(crate) bar_end_ticks: Vec<u64>,
    pub(crate) part_gains: BTreeMap<String, f64>,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct ChordChange {
    pub(crate) tick: u64,
    pub(crate) chord: String,
}

#[derive(Debug, Clone)]
pub(crate) struct ScoreLane {
    pub(crate) id: String,
    pub(crate) gain_db: f64,
    pub(crate) pattern: PerformanceEvents,
    pub(crate) sources: Vec<EventSource>,
}

/// A logical VST3 performance control expanded to an absolute musical tick.
#[derive(Debug, Clone)]
pub(crate) struct PerformanceControl {
    pub(crate) source: String,
    pub(crate) tick: u64,
    pub(crate) at_quarters: String,
    pub(crate) kind: PerformanceControlKind,
    pub(crate) sort_order: u8,
    pub(crate) path: String,
    pub(crate) section: String,
    pub(crate) occurrence: usize,
    pub(crate) bar: usize,
    pub(crate) step: String,
    pub(crate) line: usize,
    pub(crate) column: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PerformanceControlKind {
    KeySwitch {
        note: u8,
        mode: KeySwitchMode,
        down: bool,
    },
    ControlChange {
        number: u8,
        value: u8,
    },
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct EventSource {
    pub(crate) path: String,
    #[serde(skip_serializing)]
    pub(crate) trigger: bool,
    pub(crate) spelling: Option<String>,
    #[serde(skip_serializing)]
    pub(crate) token_offset: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) source_bar: Option<usize>,
    pub(crate) tick: u64,
    pub(crate) at_quarters: String,
    pub(crate) duration_quarters: String,
    pub(crate) line: usize,
    pub(crate) column: usize,
    pub(crate) section: String,
    pub(crate) bar: usize,
    pub(crate) step: String,
    pub(crate) occurrence: usize,
}

#[derive(Debug, Clone)]
pub(crate) struct ScorePlan {
    source: Source,
    pub(crate) title: String,
    pub(crate) instruments: serde_json::Map<String, Value>,
    pub(crate) production_sources: BTreeMap<String, production::SourceSpec>,
    pub(crate) production_effects: BTreeMap<String, Vec<production::EffectSpec>>,
    pub(crate) kits: BTreeMap<String, production::KitSpec>,
    pub(crate) kit_members: BTreeMap<String, String>,
    pub(crate) audio_instruments: std::collections::BTreeSet<String>,
    pub(crate) audio_clips: BTreeMap<String, Vec<production::AudioClipSpec>>,
    pub(crate) mix: Option<production::mix::Mix>,
    pub(crate) lanes: Vec<ScoreLane>,
    pub(crate) performance_controls: Vec<PerformanceControl>,
    pub(crate) sections: Vec<Occurrence>,
    pub(crate) length_ticks: u64,
    pub(crate) ticks_per_beat: u16,
    pub(crate) master: Option<Value>,
    pub(crate) fade_out_seconds: f64,
    pub(crate) timeline: PerformanceEvents,
    pub(crate) part_windows: Vec<PartWindow>,
}

#[derive(Debug, Clone)]
pub(crate) struct PartWindow {
    pub(crate) instrument: String,
    pub(crate) section_start_tick: u64,
    pub(crate) section_end_tick: u64,
    pub(crate) start_tick: u64,
    pub(crate) end_tick: u64,
}

impl ScorePlan {
    /// Resolve source metadata for a diagnostic at a score field path.
    pub(crate) fn source_detail(&self, path: &str, message: &str) -> Value {
        *Error::new(path, message).locate(&self.source).detail
    }

    pub(crate) fn position_tick(
        &self,
        section: &Occurrence,
        position: &production::Position,
    ) -> u64 {
        let bar = match position.bar {
            production::Bar::Number(n) => n,
            production::Bar::Last => section.bars,
        };
        section.bar_start_ticks[bar - 1]
            + time::tick(&position.offset, self.ticks_per_beat).expect("validated position")
    }
}

/// Parses a Score document into its YAML value without compiling it.
#[cfg(test)]
pub(crate) fn parse_document(text: &str) -> Result<Value> {
    parse::parse(text, &mut Source::default())
}

/// Parse, validate, and expand Score YAML into a musical plan.
///
/// # Errors
/// Returns a source-located error for invalid syntax, structure, or musical content.
pub(crate) fn compile(text: &str) -> Result<ScorePlan> {
    compile_with_document(text).map(|(_, plan)| plan)
}

/// Parse, validate, and expand Score YAML, returning both the parsed document
/// and the compiled musical plan without parsing twice.
///
/// # Errors
/// Returns a source-located error for invalid syntax, structure, or musical content.
pub(crate) fn compile_with_document(text: &str) -> Result<(Value, ScorePlan)> {
    let mut source = Source::default();
    let result = parse::parse(text, &mut source).and_then(|document| {
        reject_extensions(&document)?;
        let mut view = document.clone();
        let mix = view
            .as_object_mut()
            .and_then(|root| root.remove("mix"))
            .map(|value| production::mix::parse(&value))
            .transpose()?;
        let mut sources = BTreeMap::new();
        let mut effects = BTreeMap::new();
        let kits = view
            .as_object_mut()
            .and_then(|root| root.remove("kits"))
            .map(|value| production::parse_kits(&value))
            .transpose()?
            .unwrap_or_default();
        let mut kit_members = BTreeMap::new();
        let mut audio_instruments = std::collections::BTreeSet::new();
        let mut audio_clips = BTreeMap::new();
        if let Some(sections) = view.get_mut("sections").and_then(Value::as_object_mut) {
            for (name, section) in sections {
                if let Some(value) = section
                    .as_object_mut()
                    .and_then(|section| section.remove("audio_clips"))
                {
                    audio_clips.insert(
                        name.clone(),
                        production::parse_audio_clips(
                            &value,
                            &format!("sections.{name}.audio_clips"),
                        )?,
                    );
                }
            }
        }
        if let Some(instruments) = view.get_mut("instruments").and_then(Value::as_object_mut) {
            for (id, instrument) in instruments {
                if kits.contains_key(id) {
                    return Err(Error::new(
                        format!("kits.{id}"),
                        "kit id conflicts with an instrument id",
                    ));
                }
                if let Some(value) = instrument
                    .as_object_mut()
                    .and_then(|spec| spec.remove("kit"))
                {
                    let path = format!("instruments.{id}.kit");
                    let kit = string(&value, &path)?;
                    if !kits.contains_key(kit) {
                        return Err(Error::new(path, format!("undefined kit {kit}")));
                    }
                    for key in ["source", "effects", "audio", "audio_input"] {
                        if instrument.get(key).is_some() {
                            return Err(Error::new(
                                format!("instruments.{id}.{key}"),
                                "kit members cannot specify this field",
                            ));
                        }
                    }
                    if instrument.get("trigger_note_midi").is_none() {
                        return Err(Error::new(
                            format!("instruments.{id}.trigger_note_midi"),
                            "kit members require a trigger note",
                        ));
                    }
                    kit_members.insert(id.clone(), kit.to_owned());
                }
                if let Some(value) = instrument
                    .as_object_mut()
                    .and_then(|spec| spec.remove("audio"))
                {
                    if value != Value::Bool(true) {
                        return Err(Error::new(
                            format!("instruments.{id}.audio"),
                            "audio must be true",
                        ));
                    }
                    for key in ["preset", "definition", "external", "source", "audio_input"] {
                        if instrument.get(key).is_some() {
                            return Err(Error::new(
                                format!("instruments.{id}.{key}"),
                                "audio instruments cannot specify this field",
                            ));
                        }
                    }
                    audio_instruments.insert(id.clone());
                }
                if let Some(value) = instrument
                    .as_object_mut()
                    .and_then(|spec| spec.remove("effects"))
                {
                    effects.insert(
                        id.clone(),
                        production::parse_effects(&value, &format!("instruments.{id}.effects"))?,
                    );
                }
                if let Some(value) = instrument
                    .as_object_mut()
                    .and_then(|spec| spec.remove("source"))
                {
                    let path = format!("instruments.{id}.source");
                    if instrument.get("audio_input").is_some() {
                        return Err(Error::new(
                            format!("instruments.{id}.audio_input"),
                            "audio input is not supported for production sources",
                        ));
                    }
                    sources.insert(id.clone(), production::parse_source(&value, &path)?);
                }
            }
        }
        for id in kits.keys() {
            if !kit_members.values().any(|kit| kit == id) {
                return Err(Error::new(
                    format!("kits.{id}"),
                    "kit must have at least one member",
                ));
            }
            let score_key = format!("kit:{id}");
            if view
                .get("instruments")
                .and_then(Value::as_object)
                .is_some_and(|instruments| instruments.contains_key(&score_key))
            {
                return Err(Error::new(
                    format!("kits.{id}"),
                    "kit id conflicts with an instrument score id",
                ));
            }
        }
        resolve::validate_structure(&view)?;
        for (section, clips) in &audio_clips {
            for (index, clip) in clips.iter().enumerate() {
                if !audio_instruments.contains(&clip.instrument) {
                    return Err(Error::new(
                        format!("sections.{section}.audio_clips[{index}].instrument"),
                        "audio clip must reference an audio instrument",
                    ));
                }
            }
        }
        let mut additional_times: Vec<_> = audio_clips
            .values()
            .flatten()
            .map(|clip| clip.at.offset.clone())
            .collect();
        if let Some(mix) = &mix {
            additional_times.extend(
                mix.automation
                    .iter()
                    .flat_map(|lane| lane.points.iter().map(|point| point.at.offset.clone())),
            );
            additional_times.extend(mix.ducking.iter().map(|item| item.release_quarters.clone()));
        }
        let control_sources = lower::ControlSources {
            articulations: sources
                .iter()
                .map(|(id, source)| (id.clone(), source.articulations.clone()))
                .chain(
                    kits.iter()
                        .map(|(id, kit)| (id.clone(), kit.source.articulations.clone())),
                )
                .collect(),
            articulation_paths: sources
                .keys()
                .map(|id| (id.clone(), format!("instruments.{id}.source.articulations")))
                .chain(
                    kits.keys()
                        .map(|id| (id.clone(), format!("kits.{id}.source.articulations"))),
                )
                .collect(),
            kits: kits.keys().cloned().collect(),
            members: kit_members.clone(),
            audio: audio_instruments.clone(),
        };
        let mut plan = lower::lower(&view, &control_sources, &additional_times)?;
        plan.instruments = object(&document["instruments"], "instruments")?.clone();
        plan.production_sources = sources;
        plan.production_effects = effects;
        plan.kits = kits;
        plan.kit_members = kit_members;
        plan.audio_instruments = audio_instruments;
        plan.audio_clips = audio_clips;
        plan.mix = mix;
        for (section, clips) in &plan.audio_clips {
            for (index, clip) in clips.iter().enumerate() {
                let path = format!("sections.{section}.audio_clips[{index}].at");
                for occurrence in plan.sections.iter().filter(|item| item.section == *section) {
                    let bar = match clip.at.bar {
                        production::Bar::Number(n) => n,
                        production::Bar::Last => occurrence.bars,
                    };
                    if bar == 0 || bar > occurrence.bars {
                        return Err(Error::new(&path, "bar is outside the section"));
                    }
                    let offset = time::tick(&clip.at.offset, plan.ticks_per_beat)
                        .map_err(|error| error.at(&path))?;
                    if offset
                        >= occurrence.bar_end_ticks[bar - 1] - occurrence.bar_start_ticks[bar - 1]
                    {
                        return Err(Error::new(&path, "position is outside the selected bar"));
                    }
                }
            }
        }
        if let Some(lane) = plan
            .lanes
            .iter()
            .find(|lane| plan.audio_instruments.contains(&lane.id))
        {
            let path = lane.sources.first().map_or_else(
                || format!("instruments.{}", lane.id),
                |source| source.path.clone(),
            );
            return Err(Error::new(
                path,
                "audio instruments cannot receive performance events",
            ));
        }
        validate_kit_performance(&document, &plan, &source)?;
        production::mix::expand_ducking(&mut plan)?;
        production::mix::validate(&plan)?;
        Ok((document, plan))
    });
    result
        .map_err(|error| error.locate(&source))
        .map(|(document, mut plan)| {
            let sorted_indices = source.sorted_indices();
            for lane in &mut plan.lanes {
                for origin in &mut lane.sources {
                    if let Some((section, occurrence, bar, step)) =
                        tick_position(origin.tick, &plan.sections, plan.ticks_per_beat)
                    {
                        origin.section = section;
                        origin.occurrence = occurrence;
                        origin.bar = bar;
                        origin.step = step;
                    }
                    let token_location = origin
                        .token_offset
                        .zip(origin.spelling.as_deref())
                        .and_then(|(offset, token)| {
                            source.token_location_with_indices(
                                &origin.path,
                                offset,
                                token,
                                &sorted_indices,
                            )
                        });
                    if let Some((line, column)) = token_location {
                        origin.line = line;
                        origin.column = column;
                        continue;
                    }
                    (origin.line, origin.column) = source_line(&origin.path, &source);
                }
            }
            for control in &mut plan.performance_controls {
                (control.line, control.column) = source_line(&control.path, &source);
            }
            plan.source = source;
            (document, plan)
        })
}

/// Returns the form section, occurrence, bar, and step of a tick.
pub(crate) fn tick_position(
    tick: u64,
    sections: &[Occurrence],
    ticks_per_beat: u16,
) -> Option<(String, usize, usize, String)> {
    let (index, section) = sections
        .iter()
        .enumerate()
        .find(|(_, section)| tick >= section.start_tick && tick < section.end_tick)
        .or_else(|| {
            sections
                .iter()
                .enumerate()
                .next_back()
                .filter(|(_, section)| tick == section.end_tick)
        })?;
    let (numerator, denominator) = syntax::meter(&section.meter).expect("resolved meter");
    let elapsed = q(
        i64::try_from(tick - section.start_tick).expect("resolved musical time"),
        i64::from(ticks_per_beat),
    );
    let bar_length = q(i64::from(numerator) * 4, i64::from(denominator));
    let index_in_section = (&elapsed / &bar_length)
        .to_integer()
        .to_usize()
        .expect("resolved bar")
        .min(section.bars - 1);
    let step = ((elapsed
        - bar_length * q(i64::try_from(index_in_section).expect("resolved bar"), 1))
        * q(4, 1)
        + q(1, 1))
    .to_string();
    let occurrence = sections[..=index]
        .iter()
        .filter(|candidate| candidate.section == section.section)
        .count();
    Some((
        section.section.clone(),
        occurrence,
        index_in_section + 1,
        step,
    ))
}

fn source_line(path: &str, source: &Source) -> (usize, usize) {
    let mut path = path;
    loop {
        if let Some(&(line, column)) = source.positions.get(path) {
            return (line, column);
        }
        let Some(index) = path.rfind(['.', '[']) else {
            return (0, 0);
        };
        path = &path[..index];
    }
}

fn validate_kit_performance(document: &Value, plan: &ScorePlan, source: &Source) -> Result<()> {
    fn reject_gain(value: &Value, path: &str, members: &BTreeMap<String, String>) -> Result<()> {
        match value {
            Value::Object(fields) => {
                if fields
                    .get("instrument")
                    .and_then(Value::as_str)
                    .is_some_and(|id| members.contains_key(id))
                    && fields.contains_key("gain_db")
                {
                    return Err(Error::new(
                        format!("{path}.gain_db"),
                        "kit members cannot have individual event gain",
                    ));
                }
                for (key, child) in fields {
                    reject_gain(child, &format!("{path}.{key}"), members)?;
                }
            }
            Value::Array(items) => {
                for (index, child) in items.iter().enumerate() {
                    reject_gain(child, &format!("{path}[{index}]"), members)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
    if let Some(sections) = document.get("sections") {
        reject_gain(sections, "sections", &plan.kit_members)?;
    }
    if let Some(sections) = document.get("sections").and_then(Value::as_object) {
        for (section, value) in sections {
            if let Some(gains) = value.get("part_gains").and_then(Value::as_object)
                && let Some(id) = gains.keys().find(|id| plan.kit_members.contains_key(*id))
            {
                return Err(Error::new(
                    format!("sections.{section}.part_gains.{id}"),
                    "kit members cannot have individual gain automation",
                ));
            }
        }
    }
    for lane in plan
        .lanes
        .iter()
        .filter(|lane| plan.kit_members.contains_key(&lane.id))
    {
        for (event, origin) in lane.pattern.events.iter().zip(&lane.sources) {
            match event {
                MusicalEvent::Note { .. } if origin.trigger => {}
                MusicalEvent::Note { .. } => {
                    return Err(Error::new(
                        &origin.path,
                        "kit members only support trigger notes",
                    ));
                }
                _ => {
                    return Err(Error::new(
                        &origin.path,
                        "kit members cannot use instrument control events",
                    ));
                }
            }
            let gain_path = format!("{}.gain_db", origin.path);
            if source.values.contains_key(&gain_path) {
                return Err(Error::new(
                    gain_path,
                    "kit members cannot have individual event gain",
                ));
            }
        }
    }
    Ok(())
}

/// Returns every known extension site as a source field path, in document order.
fn extension_sites(document: &Value) -> Vec<(Extension, String)> {
    let mut sites = Vec::new();
    if document.get("lyrics").is_some() {
        sites.push((Extension::Lyrics, "lyrics".to_owned()));
    }
    if let Some(sections) = document.get("sections").and_then(Value::as_object) {
        for (name, section) in sections {
            if let Some(lines) = section.get("lines").and_then(Value::as_object) {
                for (line, value) in lines {
                    if value.get("lyrics").is_some() {
                        sites.push((
                            Extension::LineLyrics,
                            format!("sections.{name}.lines.{line}.lyrics"),
                        ));
                    }
                }
            }
            if let Some(events) = section.get("events").and_then(Value::as_array) {
                for (index, event) in events.iter().enumerate() {
                    if let Some(extension) = event
                        .get("kind")
                        .and_then(Value::as_str)
                        .and_then(Extension::event)
                    {
                        sites.push((extension, format!("sections.{name}.events[{index}]")));
                    }
                }
            }
        }
    }
    if let Some(macros) = document.get("macros").and_then(Value::as_object) {
        for (name, event) in macros {
            if let Some(extension) = event
                .get("kind")
                .and_then(Value::as_str)
                .and_then(Extension::event)
            {
                sites.push((extension, format!("macros.{name}")));
            }
        }
    }
    sites
}

/// Rejects the first known Score extension that Riffra cannot execute yet.
fn reject_extensions(document: &Value) -> Result<()> {
    match extension_sites(document).into_iter().next() {
        Some((extension, path)) => Err(Error::not_implemented(&path, extension)),
        None => Ok(()),
    }
}

/// Parses an `automation.control` value addressed to a MIDI continuous controller.
pub(super) fn cc_number(control: &str) -> Option<u8> {
    let number = control.strip_prefix("cc:")?;
    if number.is_empty() || !number.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    number.parse::<u8>().ok().filter(|number| *number <= 127)
}

/// Convert finite decibels to a finite linear gain, returning `None` on overflow.
pub(crate) fn gain_linear(gain_db: f64) -> Option<f64> {
    if !gain_db.is_finite() {
        return None;
    }
    let gain = 10.0_f64.powf(gain_db / 20.0);
    gain.is_finite().then_some(gain)
}

/// The value of a linear ramp at `ratio` between its endpoints.
///
/// The Score importer expands ramps and the exporter decides whether a run is
/// still one ramp with this arithmetic, so both stay on the same curve.
pub(crate) fn ramp_value(from: f32, to: f32, ratio: f64) -> f32 {
    (f64::from(from) + (f64::from(to) - f64::from(from)) * ratio) as f32
}

fn object<'a>(v: &'a Value, path: &str) -> Result<&'a serde_json::Map<String, Value>> {
    v.as_object()
        .ok_or_else(|| Error::new(path, "expected a mapping"))
}
fn array<'a>(v: &'a Value, path: &str) -> Result<&'a Vec<Value>> {
    v.as_array()
        .ok_or_else(|| Error::new(path, "expected a sequence"))
}
fn string<'a>(v: &'a Value, path: &str) -> Result<&'a str> {
    v.as_str()
        .ok_or_else(|| Error::new(path, "expected a string"))
}
fn integer(v: &Value, path: &str) -> Result<i64> {
    v.as_i64()
        .ok_or_else(|| Error::new(path, "expected an integer"))
}
fn number(v: &Value, path: &str) -> Result<f64> {
    v.as_f64()
        .filter(|n| n.is_finite())
        .ok_or_else(|| Error::new(path, "expected a finite number"))
}
fn required<'a>(v: &'a Value, key: &str, path: &str) -> Result<&'a Value> {
    v.get(key).ok_or_else(|| {
        Error::new(
            format!("{path}.{key}").trim_start_matches('.'),
            "required field is missing",
        )
    })
}
fn text_field<'a>(v: &'a Value, key: &str, path: &str) -> Result<&'a str> {
    string(required(v, key, path)?, &format!("{path}.{key}"))
}
fn optional_number(v: &Value, key: &str, default: f64, path: &str) -> Result<f64> {
    v.get(key)
        .map_or(Ok(default), |v| number(v, &format!("{path}.{key}")))
}
fn optional_int(v: &Value, key: &str, default: i64, path: &str) -> Result<i64> {
    v.get(key)
        .map_or(Ok(default), |v| integer(v, &format!("{path}.{key}")))
}
fn fields(v: &Value, allowed: &[&str], path: &str) -> Result<()> {
    for key in object(v, path)?.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(Error::new(
                format!("{path}.{key}").trim_start_matches('.'),
                format!("unknown field; expected {}", allowed.join(", ")),
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::emit::yaml;
    use super::time::{Quarter, q};
    use super::*;
    use serde_json::json;

    fn document() -> serde_json::Value {
        serde_json::json!({"meta":{"title":"Timing","bpm":120,"meter":"4/4","tuning":"12edo","reference_octave":4,"gate":1},"form":[{"section":"phrase","bars":1,"tonic":"C","scale":"ionian"}],"sections":{"phrase":{"lines":{"main":{"instrument":"part","melody":"phrase"}}}},"melodies":{"phrase":["1 - - - | 3 - - - | 5 - - - | 1' - - -"]},"instruments":{"part":{"external":true}}})
    }

    #[test]
    fn exact_placements_preserve_enharmonic_spelling_and_ignore_gate() {
        let mut doc = document();
        doc["meta"]["gate"] = serde_json::json!(0.5);
        doc["form"][0]["tonic"] = serde_json::json!("A");
        doc["form"][0]["scale"] = serde_json::json!("aeolian");
        doc["sections"]["phrase"] = serde_json::json!({"placements":[{"instrument":"part","degree":"#1","at":{"bar":1,"offset_quarters":"1/7"},"duration_quarters":"1/3"},{"instrument":"part","degree":"b2","at":{"bar":1,"offset_quarters":"1/3"},"duration_quarters":"1/3"}]});
        let plan = super::compile(&doc.to_string()).expect("exact placements");
        assert_eq!(plan.ticks_per_beat, 3360);
        let events = &plan.lanes[0].pattern.events;
        assert!(matches!(
            events[0],
            super::MusicalEvent::Note {
                tick: 480,
                duration_ticks: 1120,
                note: 70,
                ..
            }
        ));
        assert!(matches!(
            events[1],
            super::MusicalEvent::Note {
                tick: 1120,
                duration_ticks: 1120,
                note: 70,
                ..
            }
        ));
        assert_eq!(
            plan.lanes[0]
                .sources
                .iter()
                .map(|s| s.spelling.as_deref())
                .collect::<Vec<_>>(),
            [Some("#1"), Some("b2")]
        );
        doc["sections"]["phrase"]["placements"][0]["at"]["offset_quarters"] =
            serde_json::json!("1/32767");
        assert!(
            super::compile(&doc.to_string()).is_err(),
            "unrepresentable PPQ must not quantize"
        );
    }

    #[test]
    fn meter_tuplets_ties_and_partial_bars_share_one_exact_timeline() {
        let mut doc = document();
        doc["meta"]["meter"] = serde_json::json!("6/8");
        doc["meta"]["gate"] = serde_json::json!(0.5);
        doc["melodies"]["phrase"] = serde_json::json!(["[1 2 b3] | - - | . . | 4 - | 5 - | 1' -"]);
        doc["time_changes"] = serde_json::json!([{"at_quarters":"1/3","bpm":90}]);
        let plan = super::compile(&doc.to_string()).expect("6/8 tuplets");
        let events = &plan.lanes[0].pattern.events;
        assert_eq!(plan.length_ticks, 1440);
        assert_eq!(events.len(), 6);
        assert!(matches!(
            events[2],
            super::MusicalEvent::Note {
                tick: 160,
                duration_ticks: 160,
                note: 63,
                ..
            }
        ));
        assert_eq!(plan.timeline.tempo_changes[1].tick, 160);
        doc["meta"]["meter"] = serde_json::json!("3/4");
        doc["melodies"]["phrase"] = serde_json::json!(["1 - - - | - - - - | . . . ."]);
        let plan = super::compile(&doc.to_string()).expect("3/4 tie");
        assert!(matches!(
            plan.lanes[0].pattern.events[0],
            super::MusicalEvent::Note {
                duration_ticks: 480,
                ..
            }
        ));
        doc["form"][0]["last_bar_quarters"] = serde_json::json!("2");
        doc["melodies"]["phrase"] = serde_json::json!(["1 - - - | - - - -"]);
        assert_eq!(
            super::compile(&doc.to_string())
                .expect("partial bar")
                .length_ticks,
            960
        );
    }

    #[test]
    fn invalid_scores_identify_the_source_instead_of_guessing() {
        let good = document();
        let mut unknown = good.clone();
        unknown["meta"]["key"] = serde_json::json!("C");
        let mut cycle = good.clone();
        cycle["sections"]["unused"] = serde_json::json!({"from":"unused"});
        let mut conflict = good.clone();
        conflict["sections"]["phrase"]["events"] = serde_json::json!([{"kind":"mod_wheel","instrument":"part","value":0,"at":{"bar":1,"step":1}},{"kind":"mod_wheel","instrument":"part","value":1,"at":{"bar":1,"step":1}}]);
        let mut malformed = good.clone();
        malformed["sections"]["phrase"]["events"] = serde_json::json!([{"kind":"hit","instrument":"part","down":true,"at":{"bar":1,"step":1}}]);
        let cases = [
            (unknown.to_string(), "meta.key"),
            (cycle.to_string(), "sections.unused"),
            (conflict.to_string(), "sections.phrase.events[1]"),
            (malformed.to_string(), "sections.phrase.events[0].down"),
            ("meta: {title: A, title: B}".into(), "meta.title"),
            ("meta: &a {title: A}\nform: *a".into(), "meta"),
        ];
        for (text, path) in cases {
            let error = super::compile(&text).expect_err("invalid score");
            assert_eq!(error.path, path);
            let detail = &error.detail;
            assert!(detail["line"].as_u64().expect("line") > 0);
            assert!(detail["column"].as_u64().expect("column") > 0);
        }
    }

    #[test]
    fn melody_diagnostics_follow_from_replace_and_use_source_tokens() {
        let diagnostic = |doc: &serde_json::Value, melody: &str, source_path: &str| {
            let mut doc = doc.clone();
            doc["meta"]["title"] = serde_json::json!("青い夜");
            doc["sections"]["phrase"]["lines"]["main"] = serde_json::json!({
                "instrument": "part",
                "melody": melody
            });
            let yaml = super::emit::yaml(&doc);
            let text = format!("# 日本語のコメント\n{yaml}");
            let expected_token = text.find(". - - -").expect("quoted tie token") + 2;
            let error = super::compile(&text).expect_err("unmatched tie fails");
            assert_eq!(error.path, source_path);
            let detail = &error.detail;
            let before = &text[..expected_token];
            assert_eq!(
                detail["line"],
                before.bytes().filter(|byte| *byte == b'\n').count() + 1
            );
            assert_eq!(
                detail["column"],
                before
                    .rsplit('\n')
                    .next()
                    .expect("line prefix")
                    .chars()
                    .count()
                    + 1
            );
            assert_eq!(detail["actual"], "-");
            assert_eq!(detail["section"], "phrase");
            assert_eq!(detail["occurrence"], 1);
            assert_eq!(detail["bar"], 1);
            assert_eq!(detail["step"], "2");
            assert_eq!(detail["source_bar"], 1);
        };

        let mut inherited = document();
        inherited["melodies"]["source"] =
            serde_json::json!([". - - - | - - - - | - - - - | - - - -"]);
        inherited["melodies"]["from_copy"] = serde_json::json!({"from":"source"});
        diagnostic(&inherited, "from_copy", "melodies.source[0]");

        let mut replaced = document();
        replaced["melodies"]["base"] =
            serde_json::json!(["1 - - - | 3 - - - | 5 - - - | 1' - - -"]);
        replaced["melodies"]["replace_copy"] = serde_json::json!({
            "from":"base",
            "replace":{"1":". - - - | - - - - | - - - - | - - - -"}
        });
        diagnostic(&replaced, "replace_copy", "melodies.replace_copy.replace.1");

        let mut used = document();
        used["melodies"]["source"] = serde_json::json!([". - - - | - - - - | - - - - | - - - -"]);
        used["melodies"]["use_copy"] = serde_json::json!([{"use":"source","items":[1,1]}]);
        diagnostic(&used, "use_copy", "melodies.source[0]");
    }

    #[test]
    fn triggers_require_an_explicit_note_and_rolls_replace_only_pattern_drums() {
        let mut missing_note = document();
        missing_note["sections"]["phrase"] = serde_json::json!({"events":[{"kind":"hit","instrument":"part","at":{"bar":1,"step":1}}]});
        let plan = super::compile(&missing_note.to_string()).expect("default trigger note");
        assert_eq!(plan.lanes[0].pattern.events.len(), 1);
        assert!(matches!(
            plan.lanes[0].pattern.events[0],
            super::MusicalEvent::Note { note: 60, .. }
        ));
        assert!(plan.lanes[0].sources[0].trigger);

        let mut doc = document();
        doc["instruments"]["part"]["trigger_note_midi"] = serde_json::json!(36);
        doc["drums"] = serde_json::json!({"beat":{"parts":{"part":"x...|....|....|...."}}});
        doc["sections"]["phrase"] = serde_json::json!({
            "drums":"beat",
            "placements":[{"instrument":"part","degree":"1","at":{"bar":1,"step":1},"duration_quarters":"1/4"}],
            "events":[{"kind":"step_roll","instrument":"part","bar":1,"from_step":1,"through_step":1,"velocity_from":120,"velocity_to":120}]
        });
        let plan = super::compile(&doc.to_string()).expect("explicit trigger note");
        let notes = plan.lanes[0]
            .pattern
            .events
            .iter()
            .filter_map(|event| match event {
                super::MusicalEvent::Note { note, velocity, .. } => Some((*note, *velocity)),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(notes.len(), 2);
        assert!(
            notes.contains(&(36, 120)),
            "roll replaces the ordinary drum hit"
        );
        assert!(
            notes.contains(&(60, 100)),
            "explicit placement remains layered"
        );

        doc["sections"]["phrase"]["events"] = serde_json::json!([
            {"kind":"step_roll","instrument":"part","bar":1,"from_step":1,"through_step":1,"velocity_from":120,"velocity_to":120},
            {"kind":"step_roll","instrument":"part","bar":1,"from_step":1,"through_step":1,"velocity_from":100,"velocity_to":100}
        ]);
        let error = super::compile(&doc.to_string()).expect_err("overlapping rolls rejected");
        assert!(error.message.contains("overlapping drum rolls"));
    }

    #[test]
    fn instrument_pan_is_validated_and_defaults_to_center() {
        let mut doc = document();
        doc["instruments"]["part"]["pan"] = serde_json::json!(2);
        let error = super::compile(&doc.to_string()).expect_err("pan out of range");
        assert_eq!(error.path, "instruments.part.pan");
        doc["instruments"]["part"]["pan"] = serde_json::json!("left");
        assert!(super::compile(&doc.to_string()).is_err());
        doc["instruments"]["part"]["pan"] = serde_json::json!(-1);
        assert!(super::compile(&doc.to_string()).is_ok());
    }

    #[test]
    fn add_placements_append_across_inheritance_levels_and_placements_replaces() {
        let mut doc = document();
        doc["sections"] = serde_json::json!({
            "phrase": {"placements":[{"instrument":"part","degree":"1","at":{"bar":1,"step":1}}]},
            "bridge": {"from":"phrase","add_placements":[{"instrument":"part","degree":"3","at":{"bar":1,"step":2}}]},
            "final": {"from":"bridge","add_placements":[{"instrument":"part","degree":"5","at":{"bar":1,"step":3}}]},
            "solo": {"add_placements":[{"instrument":"part","degree":"3","at":{"bar":1,"step":4}}]},
            "replaced": {"from":"phrase","placements":[{"instrument":"part","degree":"5","at":{"bar":1,"step":4}}]}
        });
        let notes = |name: &str| {
            let mut doc = doc.clone();
            doc["form"][0]["section"] = serde_json::json!(name);
            let plan = super::compile(&doc.to_string()).expect(name);
            plan.lanes[0]
                .sources
                .iter()
                .map(|source| {
                    (
                        source.spelling.clone().expect("degree spelling"),
                        source.path.clone(),
                    )
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(
            notes("final"),
            [
                ("1".to_owned(), "sections.phrase.placements[0]".to_owned()),
                (
                    "3".to_owned(),
                    "sections.bridge.add_placements[0]".to_owned()
                ),
                (
                    "5".to_owned(),
                    "sections.final.add_placements[0]".to_owned()
                ),
            ]
        );
        assert_eq!(
            notes("solo"),
            [("3".to_owned(), "sections.solo.add_placements[0]".to_owned())]
        );
        assert_eq!(
            notes("replaced"),
            [("5".to_owned(), "sections.replaced.placements[0]".to_owned())]
        );
        let mut invalid = doc.clone();
        invalid["sections"]["solo"]["add_placements"] =
            serde_json::json!([{"instrument":"part","degree":"9","at":{"bar":1,"step":1}}]);
        let error = super::compile(&invalid.to_string()).expect_err("invalid placement");
        assert_eq!(error.path, "sections.solo.add_placements[0]");
        let mut invalid = doc.clone();
        invalid["sections"]["phrase"]["placements"] =
            serde_json::json!([{"instrument":"part","degree":"9","at":{"bar":1,"step":1}}]);
        let error = super::compile(&invalid.to_string()).expect_err("inherited placement");
        assert_eq!(error.path, "sections.phrase.placements[0]");
    }

    #[test]
    fn form_scale_is_optional_and_does_not_change_notes() {
        let mut doc = document();
        doc["form"][0]
            .as_object_mut()
            .expect("form entry")
            .remove("scale");
        let plan = super::compile(&doc.to_string()).expect("scale-less score compiles");
        assert!(plan.sections[0].scale.is_none());
        let occurrence = serde_json::to_value(&plan.sections[0]).expect("occurrence serializes");
        assert!(occurrence.get("scale").is_none());
        let events = serde_json::to_value(&plan.lanes[0].pattern.events).expect("events");
        doc["form"][0]["scale"] = serde_json::json!("aeolian");
        let plan = super::compile(&doc.to_string()).expect("scaled score compiles");
        assert_eq!(plan.sections[0].scale.as_deref(), Some("aeolian"));
        assert_eq!(
            serde_json::to_value(&plan.lanes[0].pattern.events).expect("events"),
            events
        );
        doc["form"][0]["scale"] = serde_json::json!("mystery");
        let error = super::compile(&doc.to_string()).expect_err("unknown scale");
        assert_eq!(error.path, "form[0].scale");
    }

    #[test]
    fn arps_honor_rests_ties_and_repeat_merging() {
        let mut doc = document();
        doc["meta"]["meter"] = serde_json::json!("2/4");
        doc["sections"]["phrase"] = serde_json::json!({
            "chords":["1:m"],
            "arp":{"instrument":"part","pattern":"up"}
        });
        doc["arps"] = serde_json::json!({"up":{"order":"0 . 2 - | - - . 1"}});
        let notes = |text: &str| {
            let plan = super::compile(text).expect("arp score compiles");
            plan.lanes[0]
                .pattern
                .events
                .iter()
                .filter_map(|event| match event {
                    super::MusicalEvent::Note {
                        tick,
                        duration_ticks,
                        ..
                    } => Some((*tick, *duration_ticks)),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(notes(&doc.to_string()), [(0, 120), (240, 480), (840, 120)]);
        doc["arps"]["up"]["order"] = serde_json::json!("1 1 - 2 | . . . .");
        assert_eq!(notes(&doc.to_string()), [(0, 120), (120, 240), (360, 120)]);
        doc["arps"]["up"]["retrigger_each_step"] = serde_json::json!(false);
        assert_eq!(notes(&doc.to_string()), [(0, 360), (360, 120)]);
        doc["arps"]["up"]["retrigger_each_step"] = serde_json::json!(true);
        doc["arps"]["up"]["order"] = serde_json::json!("- 1 . . | . . . .");
        let error = super::compile(&doc.to_string()).expect_err("tie without a note");
        assert_eq!(error.path, "sections.phrase.arp");
    }

    fn expression_document() -> Value {
        json!({
            "meta":{"title":"Expression", "bpm":120, "meter":"4/4", "tuning":"12edo", "gate":"1/2"},
            "form":[{"section":"a", "bars":1, "tonic":"C"}],
            "sections":{"a":{"lines":{"main":{"instrument":"lead", "melody":"line"}}}},
            "melodies":{"line":["1@80~ 3@115~ 5 - | 6 - . . | . . . . | . . . ."]},
            "instruments":{"lead":{"external":true, "gate":"3/4"}}
        })
    }

    fn notes(plan: &ScorePlan, id: &str) -> Vec<(Quarter, Quarter, u8, u8)> {
        plan.lanes
            .iter()
            .filter(|lane| lane.id == id)
            .flat_map(|lane| &lane.pattern.events)
            .filter_map(|event| match event {
                MusicalEvent::Note {
                    tick,
                    duration_ticks,
                    note,
                    velocity,
                } => Some((
                    q(
                        i64::try_from(*tick).unwrap(),
                        i64::from(plan.ticks_per_beat),
                    ),
                    q(
                        i64::try_from(*duration_ticks).unwrap(),
                        i64::from(plan.ticks_per_beat),
                    ),
                    *note,
                    *velocity,
                )),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn note_attributes_gate_and_legato_resolve_on_the_exact_timeline() {
        let doc = expression_document();
        let plan = compile(&doc.to_string()).unwrap();
        assert_eq!(
            notes(&plan, "lead"),
            [
                (q(0, 1), q(17, 64), 60, 80),
                (q(1, 4), q(17, 64), 64, 115),
                (q(1, 2), q(3, 8), 67, 100),
                (q(1, 1), q(3, 8), 69, 100),
            ]
        );
        for line in [
            "1~ . . . | . . . . | . . . . | . . . .",
            ". . . . | . . . . | . . . . | . . . 1~",
        ] {
            let mut invalid = doc.clone();
            invalid["melodies"]["line"] = json!([line]);
            assert!(compile(&invalid.to_string()).is_err());
        }
        let mut short_gate = doc;
        short_gate["instruments"]["lead"]["gate"] = json!("1/100");
        short_gate["melodies"]["line"] = json!(["1~ 3 . . | . . . . | . . . . | . . . ."]);
        let connected = notes(&compile(&short_gate.to_string()).unwrap(), "lead");
        assert!(connected[0].0.clone() + &connected[0].1 > connected[1].0);
        assert!(connected[0].0.clone() + &connected[0].1 < &connected[1].0 + &connected[1].1);
    }

    #[test]
    fn bass_chord_tone_tokens_follow_the_active_chord() {
        let mut doc = expression_document();
        doc["sections"]["a"] = json!({
            "chords": ["1:maj7"],
            "lines": {"main":{"instrument":"lead","melody":"line","register":"bass"}}
        });
        doc["melodies"]["line"] = json!(["c1 c3 c5 c7 | . . . . | . . . . | . . . ."]);
        assert_eq!(
            notes(&compile(&doc.to_string()).unwrap(), "lead")
                .iter()
                .map(|note| note.2)
                .collect::<Vec<_>>(),
            [36, 40, 43, 47]
        );

        doc["sections"]["a"]["chords"] = json!(["1:m7"]);
        assert_eq!(
            notes(&compile(&doc.to_string()).unwrap(), "lead")
                .iter()
                .map(|note| note.2)
                .collect::<Vec<_>>(),
            [36, 39, 43, 46]
        );

        doc["sections"]["a"]["chords"] = json!(["5:maj7/3"]);
        assert_eq!(
            notes(&compile(&doc.to_string()).unwrap(), "lead")
                .iter()
                .map(|note| note.2)
                .collect::<Vec<_>>(),
            [31, 35, 38, 42]
        );

        doc["sections"]["a"]["chords"] = json!(["1:maj"]);
        assert!(compile(&doc.to_string()).is_err());
    }

    #[test]
    fn placements_accept_chord_tone_pitch_tokens() {
        let mut doc = expression_document();
        doc["sections"]["a"] = json!({
            "chords": ["1:maj"],
            "placements": [{
                "instrument":"lead",
                "at":{"bar":1,"step":1},
                "degree":"c3",
                "duration_steps":4
            }]
        });

        assert_eq!(
            notes(&compile(&doc.to_string()).unwrap(), "lead")
                .iter()
                .map(|note| note.2)
                .collect::<Vec<_>>(),
            [64]
        );
    }

    #[test]
    fn automatic_voicing_limits_upper_tones_and_explicit_voicing_keeps_large_chords() {
        let mut doc = expression_document();
        doc["instruments"] = json!({
            "keys": {
                "external": true,
                "voicing_floor_midi": 0,
                "voicing_ceiling_midi": 127
            }
        });
        doc["sections"]["a"] = json!({
            "chords": ["1:(1,2,b3,3,4,b5,5,b6,6,b7,7)"],
            "comp": {"keys": "hold"}
        });

        let error = compile(&doc.to_string()).unwrap_err();
        assert_eq!(
            error.message,
            "automatic voicing supports at most 6 upper tones; specify an explicit voicing"
        );
        assert_eq!(error.path, "sections.a.comp.keys");

        doc["sections"]["a"]["chords"] = json!(["1:(1,2,3,4,5,6,7,9,11,13)"]);
        doc["instruments"]["keys"]["voicing"] =
            json!(["1", "2", "3", "4", "5", "6", "7", "9", "11", "13"]);
        assert_eq!(notes(&compile(&doc.to_string()).unwrap(), "keys").len(), 10);
    }

    #[test]
    fn bass_chord_tone_root_must_fit_the_instrument_range() {
        let mut doc = expression_document();
        doc["sections"]["a"] = json!({
            "chords": ["1:maj"],
            "lines": {"main":{"instrument":"lead","melody":"line","register":"bass"}}
        });
        doc["melodies"]["line"] = json!(["c1 . . . | . . . . | . . . . | . . . ."]);
        doc["instruments"]["lead"]["bass_floor_midi"] = json!(28);
        doc["instruments"]["lead"]["bass_ceiling_midi"] = json!(34);

        let error = compile(&doc.to_string()).expect_err("C2 exceeds the bass ceiling");

        assert_eq!(error.message, "bass range contains no matching pitch");
        assert_eq!(error.path, "melodies.line[0]");
    }

    #[test]
    fn automatic_accompaniment_preserves_compound_chord_intervals() {
        for (quality, expected) in [
            ("9", vec![48, 52, 55, 58, 62]),
            ("11", vec![48, 52, 55, 58, 62, 65]),
            ("13", vec![48, 52, 55, 58, 62, 65, 69]),
            ("7(b9,#11,omit5)", vec![48, 52, 58, 61, 66]),
            ("(1,b3,5,b7,#11)", vec![48, 51, 55, 58, 66]),
        ] {
            let mut doc = expression_document();
            doc["sections"]["a"] = json!({"chords":[format!("1:{quality}")],
            "comp":{"lead":"pulse"},"pad":{"instrument":"pad","pattern":"pulse"},
            "arp":{"instrument":"arp","pattern":"up"}});
            for id in ["pad", "arp"] {
                doc["instruments"][id] = json!({"external":true});
            }
            doc["comp"] = json!({"pulse":"x - - - | . . . . | . . . . | . . . ."});
            let cells: Vec<_> = (0..16)
                .map(|index| {
                    if index < expected.len() {
                        index.to_string()
                    } else {
                        ".".into()
                    }
                })
                .collect();
            let order = cells
                .chunks(4)
                .map(|beat| beat.join(" "))
                .collect::<Vec<_>>()
                .join(" | ");
            doc["arps"] = json!({"up":{"order":order}});

            let plan = compile(&doc.to_string()).unwrap();

            for id in ["lead", "pad", "arp"] {
                assert_eq!(
                    notes(&plan, id)
                        .iter()
                        .map(|note| note.2)
                        .collect::<Vec<_>>(),
                    expected,
                    "{quality}: {id}"
                );
            }
        }
    }

    #[test]
    fn voicing_precedence_is_shared_by_comp_pad_arp_and_placements() {
        let mut doc = expression_document();
        doc["instruments"]["lead"]["voicing"] = json!(["3", "7"]);
        doc["sections"]["a"] = json!({"chords":["1:m9"],
        "comp":{"lead":{"pattern":"pulse", "voicing":["9'"]}},
        "pad":{"instrument":"pad", "pattern":"pulse"},
        "arp":{"instrument":"arp", "pattern":"up", "voicing":["3", "9"]},
        "placements":[{"instrument":"lead", "at":{"bar":1,"step":9}, "chord":"1:m9", "voicing":["5,"], "duration_quarters":1}]});
        doc["instruments"]["pad"] = json!({"external":true, "voicing":["3", "7"]});
        doc["instruments"]["arp"] = json!({"external":true});
        doc["comp"] = json!({"pulse":"x - - - | . . . . | . . . . | . . . ."});
        doc["arps"] = json!({"up":{"order":"0 1 . . | . . . . | . . . . | . . . ."}});
        let plan = compile(&doc.to_string()).unwrap();
        assert_eq!(
            notes(&plan, "lead").iter().map(|n| n.2).collect::<Vec<_>>(),
            [74, 43]
        );
        assert_eq!(
            notes(&plan, "pad").iter().map(|n| n.2).collect::<Vec<_>>(),
            [51, 58]
        );
        assert_eq!(
            notes(&plan, "arp").iter().map(|n| n.2).collect::<Vec<_>>(),
            [51, 62]
        );
        doc["sections"]["a"]["comp"]["lead"] = json!("pulse");
        assert_eq!(
            notes(&compile(&doc.to_string()).unwrap(), "lead")
                .iter()
                .map(|n| n.2)
                .collect::<Vec<_>>(),
            [51, 58, 43]
        );
        let placement = &mut doc["sections"]["a"]["placements"][0];
        placement.as_object_mut().unwrap().remove("chord");
        placement["degree"] = json!("1");
        assert!(
            compile(&doc.to_string())
                .unwrap_err()
                .message
                .contains("voicing fields require chord")
        );
        doc["sections"]["a"] = json!({"chords":["1:maj/3"],
        "comp":{"lead":{"pattern":"pulse","voicing":["1,"]}}});
        let invalid = compile(&doc.to_string()).unwrap_err();
        assert!(invalid.message.contains("below the slash bass"));
        assert_eq!(invalid.path, "sections.a.comp.lead");
        doc["sections"]["a"]["comp"]["lead"]["voicing"] = json!(["1"]);
        assert_eq!(
            notes(&compile(&doc.to_string()).unwrap(), "lead")
                .iter()
                .map(|note| note.2)
                .collect::<Vec<_>>(),
            [52, 60]
        );
    }

    #[test]
    fn counter_rests_and_ties_respect_lead_silence_and_instrument_gate() {
        let mut doc = expression_document();
        doc["melodies"]["line"] = json!(["1 - - - | . . . . | 1 - - - | . . . ."]);
        doc["sections"]["a"]["counter"] =
            json!({"instrument":"counter", "pattern":"answer", "follows":["main"]});
        doc["instruments"]["counter"] = json!({"external":true});
        doc["counters"] = json!({"answer":{"when":"silent_full_beat", "cell":". 3 - 5"}});
        let plan = compile(&doc.to_string()).unwrap();
        assert_eq!(
            notes(&plan, "counter"),
            [
                (q(5, 4), q(1, 4), 64, 100),
                (q(7, 4), q(1, 8), 67, 100),
                (q(13, 4), q(1, 4), 64, 100),
                (q(15, 4), q(1, 8), 67, 100)
            ]
        );
        doc["counters"]["answer"]["cell"] = json!("- 3");
        assert!(compile(&doc.to_string()).is_err());

        doc["counters"]["answer"]["cell"] = json!("3");
        doc["melodies"]["line"] = json!(["1 - - - | - - - - | . . . . | . . . ."]);
        doc["instruments"]["lead"]["gate"] = json!("1/4");
        doc["instruments"]["layer"] = json!({"external":true,"gate":1});
        doc["sections"]["a"]["lines"]["double"] = json!({"instrument":"layer","melody":"line"});
        doc["sections"]["a"]["counter"]["follows"] = json!(["main", "double"]);
        let layered = compile(&doc.to_string()).unwrap();
        assert_eq!(notes(&layered, "lead")[0].1, q(1, 2));
        assert_eq!(notes(&layered, "layer")[0].1, q(2, 1));
        assert_eq!(
            notes(&layered, "counter")
                .iter()
                .map(|n| n.0.clone())
                .collect::<Vec<_>>(),
            [q(2, 1), q(3, 1)]
        );
    }

    #[test]
    fn swing_warps_all_grid_generators_but_keeps_explicit_events_and_tuplets() {
        let mut doc = expression_document();
        doc["meta"]["swing"] = json!({"subdivision":8,"ratio":"2/3"});
        doc["meta"]["gate"] = json!(1);
        doc["instruments"]["lead"]["gate"] = json!(1);
        doc["instruments"]["drum"] = json!({"external":true,"trigger_note_midi":36,"gate":"1/2"});
        doc["sections"]["a"]["drums"] = json!("beat");
        doc["drums"] = json!({"beat":{"parts":{"drum":"xxxx | .... | .... | ...."}}});
        doc["melodies"]["line"] = json!(["1 - 3 - | [1 2 3] | . . . . | . . . ."]);
        doc["sections"]["a"]["placements"] = json!([{"instrument":"lead", "degree":"5", "at":{"bar":1,"offset_quarters":"1/2"},"duration_quarters":"1/2"}]);
        let plan = compile(&doc.to_string()).unwrap();
        let lead = notes(&plan, "lead");
        assert!(lead.contains(&(q(0, 1), q(2, 3), 60, 100)));
        assert!(lead.contains(&(q(2, 3), q(1, 3), 64, 100)));
        assert!(lead.contains(&(q(1, 2), q(1, 2), 67, 100)));
        let tuplets: Vec<_> = lead
            .iter()
            .filter(|n| n.0 >= q(1, 1) && n.0 < q(2, 1))
            .map(|n| (n.0.clone(), n.1.clone()))
            .collect();
        assert_eq!(
            tuplets,
            [(q(1, 1), q(1, 3)), (q(4, 3), q(1, 3)), (q(5, 3), q(1, 3))]
        );
        assert_eq!(
            notes(&plan, "drum")
                .iter()
                .map(|n| (n.0.clone(), n.1.clone()))
                .collect::<Vec<_>>(),
            [
                (q(0, 1), q(1, 6)),
                (q(1, 3), q(1, 6)),
                (q(2, 3), q(1, 12)),
                (q(5, 6), q(1, 12))
            ]
        );
        assert_eq!(plan.length_ticks, 4 * u64::from(plan.ticks_per_beat));
    }
    #[test]
    fn swing_preserves_meters_and_form_overrides_without_affecting_equal_timing() {
        for (meter, beats, slots) in [("3/4", 3, 4), ("6/8", 6, 2), ("5/8", 5, 2), ("7/16", 7, 1)] {
            let mut doc = expression_document();
            doc["meta"]["meter"] = json!(meter);
            let pattern = (0..beats)
                .map(|_| vec!["1"; slots].join(" "))
                .collect::<Vec<_>>()
                .join(" | ");
            doc["melodies"]["line"] = json!([pattern]);
            let straight = compile(&doc.to_string()).unwrap();
            for subdivision in [8, 16] {
                doc["meta"]["swing"] = json!({"subdivision":subdivision,"ratio":"1/2"});
                assert_eq!(
                    notes(&compile(&doc.to_string()).unwrap(), "lead"),
                    notes(&straight, "lead")
                );
                doc["meta"]["swing"]["ratio"] = json!("2/3");
                let swung = compile(&doc.to_string()).unwrap();
                assert_eq!(
                    q(
                        i64::try_from(swung.length_ticks).unwrap(),
                        i64::from(swung.ticks_per_beat)
                    ),
                    q(
                        i64::try_from(straight.length_ticks).unwrap(),
                        i64::from(straight.ticks_per_beat)
                    )
                );
                let end = q(
                    i64::try_from(swung.length_ticks).unwrap(),
                    i64::from(swung.ticks_per_beat),
                );
                assert!(
                    notes(&swung, "lead")
                        .iter()
                        .all(|(at, duration, ..)| at + duration <= end)
                );
            }
        }
        let mut doc = expression_document();
        doc["melodies"]["line"] = json!(["1 - 3 - | . . . . | . . . . | . . . ."]);
        doc["meta"]["swing"] = json!({"subdivision":8,"ratio":"2/3"});
        doc["form"] = json!([
            {"section":"a","bars":1,"tonic":"C"},
            {"section":"a","bars":1,"tonic":"C","swing":{"subdivision":8,"ratio":"1/2"}},
            {"section":"a","bars":1,"tonic":"C"}
        ]);
        assert_eq!(
            notes(&compile(&doc.to_string()).unwrap(), "lead")
                .iter()
                .map(|n| n.0.clone())
                .collect::<Vec<_>>(),
            [q(0, 1), q(2, 3), q(4, 1), q(9, 2), q(8, 1), q(26, 3)]
        );
        for invalid in [
            json!({"subdivision":4,"ratio":"2/3"}),
            json!({"subdivision":8,"ratio":0}),
            json!({"subdivision":8,"ratio":1}),
        ] {
            doc["meta"]["swing"] = invalid;
            assert!(compile(&doc.to_string()).is_err());
        }
    }

    #[test]
    fn swing_gate_and_legato_are_shared_by_the_accompaniment_generators() {
        let mut doc = expression_document();
        doc["meta"]["swing"] = json!({"subdivision":16,"ratio":"2/3"});
        doc["sections"]["a"] = json!({"chords":["1:7"],
        "comp":{"comp":"pulse"},"pad":{"instrument":"pad","pattern":"pulse"},
        "arp":{"instrument":"arp","pattern":"pulse"},"counter":{"instrument":"counter","pattern":"pulse","follows":["silent"]},"lines":{"main":{"instrument":"lead","melody":"pulse","register":"bass"},"silent":{"instrument":"lead","melody":"silent"}}});
        doc["melodies"]["silent"] = json!([".:16"]);
        for id in ["comp", "pad", "arp", "counter"] {
            doc["instruments"][id] = json!({"external":true});
        }
        doc["melodies"]["pulse"] = json!(["1~ 3 - . | . . . . | . . . . | . . . ."]);
        doc["comp"] = json!({"pulse":"x x . . | . . . . | . . . . | . . . ."});
        doc["arps"] = json!({"pulse":{"order":"0 1 . . | . . . . | . . . . | . . . ."}});
        doc["counters"] = json!({"pulse":{"when":"silent_full_beat","cell":"1 3 - ."}});
        let plan = compile(&doc.to_string()).unwrap();
        assert_eq!(notes(&plan, "lead")[0].1, q(1, 3) + q(1, 64));
        assert_eq!(notes(&plan, "lead")[1].0, q(1, 3));
        for id in ["comp", "pad", "arp"] {
            let events = notes(&plan, id);
            assert!(
                events.iter().any(|n| n.0 == q(0, 1) && n.1 == q(1, 6)),
                "{id}"
            );
            assert!(
                events.iter().any(|n| n.0 == q(1, 3) && n.1 == q(1, 12)),
                "{id}"
            );
        }
        assert_eq!(notes(&plan, "counter")[1].0, q(1, 3));
        assert_eq!(notes(&plan, "counter")[1].1, q(1, 4));
    }

    #[test]
    fn bar_conditions_select_drum_overrides() {
        let mut doc = expression_document();
        doc["form"] = json!([{"section":"a","bars":4,"tonic":"C"}]);
        doc["sections"]["a"] = json!({
        "chords":["1:maj","1:maj","1:maj","1:maj"],
        "drums":"beat"});
        doc["instruments"]["drum"] = json!({"external":true,"trigger_note_midi":36});
        doc["drums"] = json!({"beat":{"parts":{"drum":"x...|....|....|...."},
        "overrides":[{"when":{"even":true},"parts":{"drum":"X...|....|....|...."}}]}});
        let plan = compile(&doc.to_string()).unwrap();
        assert_eq!(
            notes(&plan, "drum")
                .iter()
                .map(|n| (n.0.clone(), n.2, n.3))
                .collect::<Vec<_>>(),
            [
                (q(0, 1), 36, 96),
                (q(4, 1), 36, 120),
                (q(8, 1), 36, 96),
                (q(12, 1), 36, 120)
            ]
        );
    }

    #[test]
    fn pad_hold_is_builtin_and_refollows_chord_changes() {
        let mut doc = expression_document();
        doc["sections"]["a"] =
            json!({"chords":["1:maj 4:maj"], "pad":{"instrument":"pad","pattern":"hold"}});
        doc["instruments"]["pad"] = json!({"external":true});
        let plan = compile(&doc.to_string()).unwrap();
        assert_eq!(
            notes(&plan, "pad"),
            [
                (q(0, 1), q(1, 1), 48, 100),
                (q(0, 1), q(1, 1), 52, 100),
                (q(0, 1), q(1, 1), 55, 100),
                (q(2, 1), q(1, 1), 53, 100),
                (q(2, 1), q(1, 1), 57, 100),
                (q(2, 1), q(1, 1), 60, 100)
            ]
        );
        doc["form"] =
            json!([{"section":"a","bars":4,"tonic":"C"},{"section":"a","bars":4,"tonic":"C"}]);
        doc["sections"]["a"]["chords"] = json!(["1:maj", "5:maj", "NC", "1:maj"]);
        let reset = compile(&doc.to_string()).unwrap();
        for at in [q(0, 1), q(12, 1), q(16, 1), q(28, 1)] {
            assert_eq!(
                notes(&reset, "pad")
                    .into_iter()
                    .filter(|n| n.0 == at)
                    .map(|n| n.2)
                    .collect::<Vec<_>>(),
                [48, 52, 55]
            );
        }
        doc["comp"] = json!({"hold":"x - - - | . . . . | . . . . | . . . ."});
        let error = compile(&doc.to_string()).unwrap_err();
        assert_eq!(error.path, "comp.hold");
    }

    #[test]
    fn pattern_lengths_assertions_and_swing_share_the_section_timeline() {
        let mut doc = expression_document();
        let expected = notes(&compile(&doc.to_string()).unwrap(), "lead");
        doc["melodies"]["line"] = json!(["1@80~ 3@115~ 5:2 | 6:2 .:10"]);
        assert_eq!(notes(&compile(&doc.to_string()).unwrap(), "lead"), expected);

        doc["melodies"]["line"] = json!(["1 | .:15"]);
        let error = compile(&doc.to_string()).unwrap_err();
        assert_eq!(error.path, "melodies.line[0]");
        assert_eq!(
            error.message,
            "boundary assertion is not at the requested boundary"
        );
        let detail = &error.detail;
        assert_eq!(detail["actual"], "|");
        assert!(detail["column"].as_u64().unwrap() > 0);

        doc["form"][0]["bars"] = json!(2);
        doc["instruments"]["lead"]["gate"] = json!(1);
        doc["meta"]["swing"] = json!({"subdivision":8,"ratio":"2/3"});
        doc["melodies"]["line"] = json!(["1:18 3:14"]);
        let plan = compile(&doc.to_string()).unwrap();
        assert_eq!(
            notes(&plan, "lead"),
            [(q(0, 1), q(14, 3), 60, 100), (q(14, 3), q(10, 3), 64, 100)]
        );

        doc["meta"]["meter"] = json!("3/4");
        doc["form"][0]["bars"] = json!(1);
        doc["sections"]["a"]["lines"]["main"]["loop"] = json!(true);
        doc["melodies"]["line"] = json!(["[1 3]:6"]);
        let plan = compile(&doc.to_string()).unwrap();
        assert_eq!(
            notes(&plan, "lead")
                .iter()
                .map(|n| n.0.clone())
                .collect::<Vec<_>>(),
            [q(0, 1), q(5, 6), q(5, 3), q(7, 3)]
        );
        doc["melodies"]["line"] = json!(["[1 3] .:2"]);
        let error = compile(&doc.to_string()).unwrap_err();
        assert_eq!(error.path, "melodies.line[0]");
        assert_eq!(error.message, "tuplet must start at an interval boundary");
        doc["melodies"]["line"] = json!(["1:5"]);
        let error = compile(&doc.to_string()).unwrap_err();
        assert_eq!(error.path, "sections.a.lines.main");
        assert_eq!(
            error.message,
            "melody length must match section length or divide it with loop"
        );
    }

    #[test]
    fn melody_items_preserve_references_replacement_lengths_and_pickups() {
        let mut doc = expression_document();
        doc["instruments"]["lead"]["gate"] = json!(1);
        doc["melodies"] = json!({"base":["1:8","3:8"],"changed":{"from":"base","replace":{"2":"5:8"}},"line":[{"use":"changed","items":[2,2]},{"use":"changed","items":[2,2]}]});
        assert_eq!(
            notes(&compile(&doc.to_string()).unwrap(), "lead"),
            [(q(0, 1), q(2, 1), 67, 100), (q(2, 1), q(2, 1), 67, 100)]
        );
        doc["melodies"]["changed"]["replace"]["2"] = json!("5:7");
        let error = compile(&doc.to_string()).unwrap_err();
        assert_eq!(error.path, "melodies.changed.replace.2");
        assert_eq!(
            error.message,
            "replacement item length must equal source length"
        );

        doc["melodies"]["changed"]["replace"]["2"] = json!("5:8");
        doc["melodies"]["line"] = json!([{"use":"changed","items":[2,2],"shift_steps":-2},".:8"]);
        doc["sections"]["a"]["placements"] =
            json!([{ "instrument":"lead","melody":"line","at":{"bar":1,"step":5},"gain_db":-6 }]);
        doc["sections"]["a"]
            .as_object_mut()
            .unwrap()
            .remove("lines");
        assert_eq!(
            notes(&compile(&doc.to_string()).unwrap(), "lead"),
            [(q(1, 2), q(2, 1), 67, 100)]
        );
        doc["sections"]["a"]
            .as_object_mut()
            .unwrap()
            .remove("placements");
        doc["sections"]["a"]["lines"] = json!({"main":{"instrument":"lead","melody":"line"}});

        doc["form"] =
            json!([{"section":"intro","bars":1,"tonic":"C"},{"section":"a","bars":2,"tonic":"C"}]);
        doc["sections"]["intro"] = json!({});
        doc["sections"]["a"]["lines"]["main"]["loop"] = json!(true);
        doc["melodies"] = json!({"line":{"pickup_steps":3,"items":["5 6 7 || 1:16"]}});
        assert_eq!(
            notes(&compile(&doc.to_string()).unwrap(), "lead"),
            [
                (q(13, 4), q(1, 4), 67, 100),
                (q(7, 2), q(1, 4), 69, 100),
                (q(15, 4), q(1, 4), 71, 100),
                (q(4, 1), q(4, 1), 60, 100),
                (q(8, 1), q(4, 1), 60, 100)
            ]
        );
        doc["form"] = json!([{"section":"a","bars":1,"tonic":"C"}]);
        let error = compile(&doc.to_string()).unwrap_err();
        assert_eq!(error.path, "melodies.line.items[0]");
        assert_eq!(error.message, "melody note begins before score");

        doc["melodies"]["line"]["items"] = json!(["5 6 7 || 1:16", "3:16"]);
        doc["sections"]["a"]["lines"]["main"]["slice_items"] = json!([2, 2]);
        assert_eq!(
            notes(&compile(&doc.to_string()).unwrap(), "lead"),
            [(q(0, 1), q(4, 1), 64, 100)]
        );
    }

    #[test]
    fn melody_registers_tonic_overrides_and_chord_tones_resolve_pitch() {
        let mut doc = expression_document();
        doc["sections"]["a"]["chords"] = json!(["1:m7/5"]);
        doc["sections"]["a"]["lines"]["main"]["register"] = json!("bass");
        doc["melodies"]["line"] =
            json!({"relative_to":"chord_bass","items":["1:4 b3:4 c3:4 c7:4"]});
        assert_eq!(
            notes(&compile(&doc.to_string()).unwrap(), "lead")
                .iter()
                .map(|n| n.2)
                .collect::<Vec<_>>(),
            [31, 34, 39, 46]
        );
        doc["sections"]["a"]["lines"]["main"]["tonic"] = json!("D");
        let error = compile(&doc.to_string()).unwrap_err();
        assert_eq!(error.path, "sections.a.lines.main");
        assert_eq!(error.message, "tonic cannot override chord_bass material");
        doc["melodies"]["line"]["relative_to"] = json!("tonic");
        assert_eq!(
            notes(&compile(&doc.to_string()).unwrap(), "lead")
                .iter()
                .map(|n| n.2)
                .collect::<Vec<_>>(),
            [38, 41, 39, 46]
        );
    }

    #[test]
    fn articulation_and_dynamics_combine_before_velocity_validation() {
        let mut doc = expression_document();
        doc["melodies"]["line"] = json!(["1^!@110:4 3_:4 5:8"]);
        doc["instruments"]["lead"]["articulations"] =
            json!({"staccato":{"gate":"1/3"},"tenuto":{"velocity":-4}});
        doc["sections"]["a"]["events"] = json!([{"kind":"dynamics","instrument":"lead","at":{"bar":1,"step":1},"duration_quarters":4,"from":-20,"to":-10}]);
        assert_eq!(
            notes(&compile(&doc.to_string()).unwrap(), "lead"),
            [
                (q(0, 1), q(1, 3), 60, 106),
                (q(1, 1), q(1, 1), 64, 78),
                (q(2, 1), q(3, 2), 67, 85)
            ]
        );
        doc["sections"]["a"]["events"][0]["from"] = json!(10);
        let error = compile(&doc.to_string()).unwrap_err();
        assert_eq!(error.path, "melodies.line[0]");
        assert_eq!(error.message, "final velocity must be 1..127");
        doc["sections"]["a"]["events"][0]["from"] = json!(-20);
        let duplicate = doc["sections"]["a"]["events"][0].clone();
        doc["sections"]["a"]["events"]
            .as_array_mut()
            .unwrap()
            .push(duplicate);
        let error = compile(&doc.to_string()).unwrap_err();
        assert_eq!(error.path, "sections.a.events[0]");
        assert_eq!(error.message, "overlapping dynamics for instrument");
    }

    #[test]
    fn control_automation_samples_exact_positions_and_detects_conflicts() {
        let mut doc = expression_document();
        doc["sections"]["a"]["events"] = json!([{"kind":"automation","instrument":"lead","at":{"bar":1,"step":1},"duration_quarters":"1/32","control":"pitch_bend","from_value":-1,"to_value":1}]);
        let plan = compile(&doc.to_string()).unwrap();
        let controls = plan.lanes[0]
            .pattern
            .events
            .iter()
            .filter_map(|e| {
                if let MusicalEvent::PitchBend { tick, value } = e {
                    Some((
                        q(
                            i64::try_from(*tick).unwrap(),
                            i64::from(plan.ticks_per_beat),
                        ),
                        *value,
                    ))
                } else {
                    None
                }
            })
            .collect::<Vec<_>>();
        assert_eq!(
            controls,
            [(q(0, 1), -1.0), (q(1, 64), 0.0), (q(1, 32), 1.0)]
        );
        doc["sections"]["a"]["events"].as_array_mut().unwrap().push(json!({"kind":"pitch_bend","instrument":"lead","at":{"bar":1,"offset_quarters":"1/128"},"value":0}));
        let error = compile(&doc.to_string()).unwrap_err();
        assert_eq!(error.path, "sections.a.events[1]");
        assert_eq!(error.message, "control conflicts with automation interval");
    }

    #[test]
    fn instrument_swing_and_offsets_apply_after_notated_expressions() {
        let mut doc = expression_document();
        doc["meta"]["swing"] = json!({"subdivision":8,"ratio":"2/3"});
        doc["form"][0]["swing"] = json!({"subdivision":8,"ratio":"3/4"});
        doc["instruments"]["lead"]["swing"] = json!({"subdivision":8,"ratio":"1/2"});
        doc["instruments"]["lead"]["gate"] = json!(1);
        doc["instruments"]["lead"]["timing_offset_steps"] = json!("1/2");
        doc["melodies"]["line"] = json!(["1:2 3:14"]);
        assert_eq!(
            notes(&compile(&doc.to_string()).unwrap(), "lead"),
            [(q(1, 8), q(1, 2), 60, 100), (q(5, 8), q(27, 8), 64, 100)]
        );
        doc["instruments"]["lead"]["timing_offset_steps"] = json!("-1/2");
        let error = compile(&doc.to_string()).unwrap_err();
        assert_eq!(error.path, "melodies.line[0]");
        assert_eq!(error.message, "timing offset places event outside score");
    }

    #[test]
    fn drum_phrases_repeat_and_bar_lists_select_overrides() {
        let mut doc = expression_document();
        doc["form"][0]["bars"] = json!(4);
        doc["sections"]["a"] = json!({"drums":"beat"});
        doc["instruments"]["drum"] = json!({"external":true,"trigger_note_midi":36});
        doc["drums"] = json!({"beat":{"parts":{"drum":["x... .... .... ....",".... x... .... ...."]},"overrides":[{"when":{"bars":[3,"last"]},"parts":{"drum":".... .... X... ...."}}]}});
        assert_eq!(
            notes(&compile(&doc.to_string()).unwrap(), "drum")
                .iter()
                .map(|n| (n.0.clone(), n.3))
                .collect::<Vec<_>>(),
            [
                (q(0, 1), 96),
                (q(5, 1), 96),
                (q(10, 1), 120),
                (q(14, 1), 120)
            ]
        );
        doc["form"][0]["bars"] = json!(3);
        let error = compile(&doc.to_string()).unwrap_err();
        assert_eq!(error.path, "drums.beat.parts.drum");
        assert_eq!(
            error.message,
            "section bars must be a multiple of the phrase length"
        );
    }

    #[test]
    fn comp_and_arp_patterns_take_bar_phrases_and_overrides_like_drums() {
        let mut doc = expression_document();
        doc["form"][0]["bars"] = json!(4);
        doc["sections"]["a"] = json!({"chords":["1:maj","1:maj","1:maj","1:maj"],
        "comp":{"keys":"pulse"},"arp":{"instrument":"arp","pattern":"walk"}});
        for id in ["keys", "arp"] {
            doc["instruments"][id] = json!({"external":true});
        }
        doc["comp"] = json!({"pulse":{
            "pattern":["x . . . | . . . . | . . . . | . . . .", ". . . . | x . . . | . . . . | . . . ."],
            "overrides":[{"when":{"bars":["last"]},"pattern":". . . . | . . . . | x . . . | . . . ."}]}});
        doc["arps"] = json!({"walk":{
            "order":["0 . . . | . . . . | . . . . | . . . .", ". 1 . . | . . . . | . . . . | . . . ."],
            "overrides":[{"when":{"every":4},"order":". . . . | . . . . | . . . . | 2 . . ."}]}});
        let starts = |plan: &ScorePlan, id: &str| {
            let mut starts: Vec<_> = notes(plan, id).into_iter().map(|n| n.0).collect();
            starts.dedup();
            starts
        };
        let plan = compile(&doc.to_string()).unwrap();
        assert_eq!(starts(&plan, "keys"), [q(0, 1), q(5, 1), q(8, 1), q(14, 1)]);
        assert_eq!(starts(&plan, "arp"), [q(0, 1), q(17, 4), q(8, 1), q(15, 1)]);
        doc["form"][0]["bars"] = json!(3);
        doc["sections"]["a"]["chords"] = json!(["1:maj", "1:maj", "1:maj"]);
        let error = compile(&doc.to_string()).unwrap_err();
        assert_eq!(error.path, "comp.pulse");
        assert_eq!(
            error.message,
            "section bars must be a multiple of the phrase length"
        );
    }

    #[test]
    fn anticipated_harmony_holds_across_bar_heads_and_guides_bass() {
        let mut doc = expression_document();
        doc["form"][0]["bars"] = json!(2);
        doc["sections"]["a"] = json!({"chords":["1:maj","<4:maj"],"pad":{"instrument":"pad","pattern":"hold"},"lines":{"main":{"instrument":"lead","melody":"line","register":"bass"}}});
        doc["instruments"]["pad"] = json!({"external":true,"gate":1});
        doc["instruments"]["lead"]["gate"] = json!(1);
        doc["melodies"]["line"] = json!({"relative_to":"chord_bass","items":[".:15 1:17"]});
        let plan = compile(&doc.to_string()).unwrap();
        assert_eq!(notes(&plan, "lead"), [(q(15, 4), q(17, 4), 29, 100)]);
        assert_eq!(
            notes(&plan, "pad"),
            [
                (q(0, 1), q(15, 4), 48, 100),
                (q(0, 1), q(15, 4), 52, 100),
                (q(0, 1), q(15, 4), 55, 100),
                (q(15, 4), q(17, 4), 53, 100),
                (q(15, 4), q(17, 4), 57, 100),
                (q(15, 4), q(17, 4), 60, 100)
            ]
        );
        assert_eq!(
            plan.sections[0].chords[1].tick,
            15 * u64::from(plan.ticks_per_beat) / 4
        );
        assert_eq!(
            plan.lanes.iter().find(|l| l.id == "pad").unwrap().sources[3]
                .spelling
                .as_deref(),
            Some("4:maj")
        );
        let mut crossing = doc.clone();
        crossing["form"] = json!([{"section":"before","bars":1,"tonic":"C"},{"section":"after","bars":1,"tonic":"C"}]);
        crossing["sections"] = json!({"before":{"chords":["1:maj"],"pad":{"instrument":"pad","pattern":"hold"}},"after":{"chords":["<4:maj"],"pad":{"instrument":"pad","pattern":"hold"}}});
        let crossing = compile(&crossing.to_string()).unwrap();
        assert_eq!(
            crossing.sections[1].chords[0].tick,
            15 * u64::from(crossing.ticks_per_beat) / 4
        );
        assert_eq!(
            notes(&crossing, "pad")
                .iter()
                .filter(|n| n.0 == q(4, 1))
                .map(|n| n.2)
                .collect::<Vec<_>>(),
            [53, 57, 60]
        );
        doc["sections"]["a"]["chords"] = json!(["1:maj", "<<<<<<<<<<<<<<<<4:maj"]);
        let error = compile(&doc.to_string()).unwrap_err();
        assert_eq!(error.path, "sections");
        assert_eq!(
            error.message,
            "chord anticipation must follow previous chord change and remain within score"
        );
    }

    #[test]
    fn tempo_ramps_expand_to_steps_and_reject_intervening_changes() {
        let mut doc = expression_document();
        doc["time_changes"] = json!([{"at_quarters":1,"bpm":60,"over_quarters":1},{"at_quarters":2,"bpm":120,"over_quarters":"1/2"}]);
        let plan = compile(&doc.to_string()).unwrap();
        let tempos = plan
            .timeline
            .tempo_changes
            .iter()
            .map(|t| {
                (
                    q(
                        i64::try_from(t.tick).unwrap(),
                        i64::from(plan.ticks_per_beat),
                    ),
                    t.bpm,
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(
            tempos,
            [
                (q(0, 1), 120.0),
                (q(1, 1), 105.0),
                (q(5, 4), 90.0),
                (q(3, 2), 75.0),
                (q(7, 4), 60.0),
                (q(2, 1), 90.0),
                (q(9, 4), 120.0)
            ]
        );
        doc["time_changes"]
            .as_array_mut()
            .unwrap()
            .push(json!({"at_quarters":"3/2","bpm":100}));
        let error = compile(&doc.to_string()).unwrap_err();
        assert_eq!(error.path, "time_changes[0]");
        assert_eq!(error.message, "tempo change overlaps tempo ramp");
    }

    const EXTENSION_SCORE: &str = include_str!("../../testdata/score-extensions.yaml");

    fn extension_document() -> serde_json::Value {
        let mut source = Source::default();
        parse::parse(EXTENSION_SCORE, &mut source).expect("the extension fixture parses")
    }

    #[test]
    fn performance_controls_expand_keyswitches_cc_and_conflicts() {
        let mut doc = document();
        doc["instruments"]["part"] = json!({
            "source": {
                "vst3": {"plugin": "Synth"},
                "articulations": {
                    "default": {"keyswitch": 24, "mode": "latch"},
                    "mute": {"keyswitch": 26, "mode": "latch"},
                    "open": {"keyswitch": 27, "mode": "hold"},
                    "harmonic": {"cc": {"number": 68, "value": 127, "reset": 0}}
                }
            }
        });
        doc["sections"]["phrase"]["events"] = json!([
            {"kind": "articulation", "instrument": "part", "name": "mute", "at": {"bar": 1, "step": 1}, "duration_quarters": 1},
            {"kind": "articulation", "instrument": "part", "name": "open", "at": {"bar": 1, "step": 5}, "duration_quarters": 1},
            {"kind": "cc", "instrument": "part", "number": 11, "value": 96, "at": {"bar": 1, "step": 9}}
        ]);
        let plan = compile(&yaml(&doc)).unwrap();
        let controls = &plan.performance_controls;
        assert!(matches!(
            controls[0].kind,
            PerformanceControlKind::KeySwitch {
                note: 26,
                down: true,
                mode: KeySwitchMode::Latch
            }
        ));
        assert_eq!(controls[0].tick, 0);
        assert!(matches!(
            controls[1].kind,
            PerformanceControlKind::KeySwitch {
                note: 27,
                down: true,
                mode: KeySwitchMode::Hold
            }
        ));
        assert_eq!(controls[1].at_quarters, "1");
        assert!(matches!(
            controls[2].kind,
            PerformanceControlKind::KeySwitch {
                note: 27,
                down: false,
                ..
            }
        ));
        assert!(matches!(
            controls[3].kind,
            PerformanceControlKind::ControlChange {
                number: 11,
                value: 96
            }
        ));
        assert_eq!(controls[3].tick, 2 * u64::from(plan.ticks_per_beat));
        assert_eq!(controls[3].section, "phrase");
        assert_eq!(controls[3].occurrence, 1);
        assert_eq!(controls[3].bar, 1);
        assert_eq!(controls[3].step, "9");
        assert!(controls[3].line > 0);

        doc["instruments"]["kick"] = json!({"kit": "drums", "trigger_note_midi": 36});
        doc["kits"] = json!({"drums": {"source": {
            "vst3": {"plugin": "Drums"},
            "articulations": {
                "default": {"keyswitch": 24, "mode": "latch"},
                "mute": {"keyswitch": 26, "mode": "latch"}
            }
        }}});
        doc["sections"]["phrase"]["events"] = json!([
            {"kind": "articulation", "instrument": "drums", "name": "mute", "at": {"bar": 1, "step": 1}, "duration_quarters": 1},
            {"kind": "automation", "instrument": "drums", "control": "cc:74", "from_value": 0, "to_value": 127, "at": {"bar": 1, "step": 9}, "duration_quarters": 1}
        ]);
        let kit_plan = compile(&yaml(&doc)).unwrap();
        assert!(
            kit_plan
                .performance_controls
                .iter()
                .all(|control| control.source == "drums")
        );
        assert!(kit_plan.performance_controls.iter().any(|control| matches!(
            control.kind,
            PerformanceControlKind::ControlChange {
                number: 74,
                value: 0
            }
        )));

        doc["sections"]["phrase"]["events"] = json!([
            {"kind": "cc", "instrument": "part", "number": 11, "value": 96, "at": {"bar": 1, "step": 1}},
            {"kind": "automation", "instrument": "part", "control": "cc:11", "from_value": 96, "to_value": 64, "at": {"bar": 1, "step": 1}, "duration_quarters": 1}
        ]);
        assert_eq!(
            compile(&yaml(&doc)).unwrap_err().path,
            "sections.phrase.events[0]"
        );

        doc["sections"]["phrase"]["events"] = json!([
            {"kind": "articulation", "instrument": "part", "name": "open", "at": {"bar": 1, "step": 1}, "duration_quarters": 1},
            {"kind": "articulation", "instrument": "part", "name": "open", "at": {"bar": 1, "step": 5}, "duration_quarters": 1}
        ]);
        let adjacent = compile(&yaml(&doc)).unwrap();
        assert_eq!(
            adjacent
                .performance_controls
                .iter()
                .map(|control| control.kind)
                .collect::<Vec<_>>(),
            [
                PerformanceControlKind::KeySwitch {
                    note: 27,
                    mode: KeySwitchMode::Hold,
                    down: true
                },
                PerformanceControlKind::KeySwitch {
                    note: 27,
                    mode: KeySwitchMode::Hold,
                    down: false
                }
            ]
        );
        assert_eq!(adjacent.performance_controls[0].tick, 0);
        assert_eq!(
            adjacent.performance_controls[1].tick,
            2 * u64::from(adjacent.ticks_per_beat)
        );

        doc["sections"]["phrase"]["events"] = json!([
            {"kind": "articulation", "instrument": "part", "name": "open", "at": {"bar": 1, "step": 13}, "duration_quarters": 1}
        ]);
        let ending = compile(&yaml(&doc)).unwrap();
        let last = ending.performance_controls.last().expect("hold release");
        assert_eq!(last.tick, ending.length_ticks);
        assert!(matches!(
            last.kind,
            PerformanceControlKind::KeySwitch {
                note: 27,
                down: false,
                ..
            }
        ));

        doc["sections"]["phrase"]["events"] = json!([
            {"kind": "articulation", "instrument": "part", "name": "mute", "at": {"bar": 1, "step": 13}, "duration_quarters": 1}
        ]);
        let final_latch = compile(&yaml(&doc)).unwrap();
        assert_eq!(final_latch.performance_controls.len(), 2);
        assert_eq!(final_latch.performance_controls[0].tick, 0);
        assert!(matches!(
            final_latch.performance_controls[0].kind,
            PerformanceControlKind::KeySwitch { note: 24, .. }
        ));
        assert_ne!(
            final_latch.performance_controls[1].tick,
            final_latch.length_ticks
        );

        doc["sections"]["phrase"]["events"] = json!([
            {"kind": "mod_wheel", "instrument": "part", "value": 0.5, "at": {"bar": 1, "step": 1}},
            {"kind": "automation", "instrument": "part", "control": "cc:1", "from_value": 0, "to_value": 127, "at": {"bar": 1, "step": 1}, "duration_quarters": 1}
        ]);
        let error = compile(&yaml(&doc)).unwrap_err();
        assert_eq!(error.path, "sections.phrase.events[0]");
        assert!(
            error
                .message
                .contains("VST3 instruments support only note, articulation, and cc")
        );

        doc["sections"]["phrase"]["events"] = json!([
            {"kind": "articulation", "instrument": "part", "name": "mute", "at": {"bar": 1, "step": 1}, "duration_quarters": 2},
            {"kind": "articulation", "instrument": "part", "name": "open", "at": {"bar": 1, "step": 5}, "duration_quarters": 1}
        ]);
        assert_eq!(
            compile(&yaml(&doc)).unwrap_err().path,
            "sections.phrase.events[1]"
        );

        doc["sections"]["phrase"]["events"] = json!([
            {"kind": "articulation", "instrument": "part", "name": "harmonic", "at": {"bar": 1, "step": 1}, "duration_quarters": 1},
            {"kind": "cc", "instrument": "part", "number": 68, "value": 64, "at": {"bar": 1, "step": 5}}
        ]);
        let boundary = compile(&yaml(&doc)).unwrap();
        let boundary_tick = u64::from(boundary.ticks_per_beat);
        let values = boundary
            .performance_controls
            .iter()
            .filter(|control| control.tick == boundary_tick)
            .filter_map(|control| match control.kind {
                PerformanceControlKind::ControlChange { number: 68, value } => Some(value),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(values, [0, 64]);

        doc["sections"]["phrase"]["events"] = json!([
            {"kind": "articulation", "instrument": "part", "name": "missing", "at": {"bar": 1, "step": 1}, "duration_quarters": 1}
        ]);
        assert_eq!(
            compile(&yaml(&doc)).unwrap_err().path,
            "sections.phrase.events[0].name"
        );

        doc["sections"]["phrase"]["events"] = json!([
            {"kind": "articulation", "instrument": "part", "name": "default", "at": {"bar": 1, "step": 1}, "duration_quarters": 1}
        ]);
        assert_eq!(
            compile(&yaml(&doc)).unwrap_err().path,
            "sections.phrase.events[0].name"
        );
    }

    #[test]
    fn performance_control_transitions_end_the_previous_state() {
        let mut doc = document();
        doc["instruments"]["part"] = json!({
            "source": {
                "vst3": {"plugin": "Synth"},
                "articulations": {
                    "default": {"keyswitch": 24, "mode": "latch"},
                    "mute": {"keyswitch": 26, "mode": "latch"},
                    "open": {"keyswitch": 27, "mode": "hold"},
                    "closed": {"keyswitch": 28, "mode": "hold"},
                    "expression": {"cc": {"number": 11, "value": 96, "reset": 64}},
                    "swell": {"cc": {"number": 11, "value": 32, "reset": 0}}
                }
            }
        });
        let compile_document =
            |doc: &serde_json::Value| compile(&yaml(doc)).expect("performance control transition");
        let key_switches = |plan: &ScorePlan| {
            plan.performance_controls
                .iter()
                .filter_map(|control| match control.kind {
                    PerformanceControlKind::KeySwitch { note, down, .. } => {
                        Some((control.tick, note, down))
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let controller_values = |plan: &ScorePlan| {
            plan.performance_controls
                .iter()
                .filter_map(|control| match control.kind {
                    PerformanceControlKind::ControlChange { number: 11, value } => {
                        Some((control.tick, value))
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
        };

        doc["sections"]["phrase"]["events"] = json!([
            {"kind":"articulation","instrument":"part","name":"mute","at":{"bar":1,"step":1},"duration_quarters":1},
            {"kind":"articulation","instrument":"part","name":"expression","at":{"bar":1,"step":5},"duration_quarters":1}
        ]);
        let plan = compile_document(&doc);
        let beat = u64::from(plan.ticks_per_beat);
        assert_eq!(
            key_switches(&plan),
            [(0, 26, true), (beat, 24, true)],
            "a latch interval returns to default before an adjacent controller interval"
        );
        assert_eq!(controller_values(&plan), [(beat, 96), (2 * beat, 64)]);

        doc["sections"]["phrase"]["events"] = json!([
            {"kind":"articulation","instrument":"part","name":"expression","at":{"bar":1,"step":1},"duration_quarters":1},
            {"kind":"articulation","instrument":"part","name":"mute","at":{"bar":1,"step":5},"duration_quarters":1}
        ]);
        let plan = compile_document(&doc);
        assert_eq!(
            key_switches(&plan),
            [(0, 24, true), (beat, 26, true), (2 * beat, 24, true)]
        );
        assert_eq!(controller_values(&plan), [(0, 96), (beat, 64)]);

        doc["sections"]["phrase"]["events"] = json!([
            {"kind":"articulation","instrument":"part","name":"open","at":{"bar":1,"step":1},"duration_quarters":1},
            {"kind":"articulation","instrument":"part","name":"closed","at":{"bar":1,"step":5},"duration_quarters":1}
        ]);
        let plan = compile_document(&doc);
        assert_eq!(
            key_switches(&plan),
            [
                (0, 27, true),
                (beat, 27, false),
                (beat, 28, true),
                (2 * beat, 28, false)
            ],
            "adjacent holds release before the next press without overlapping"
        );

        doc["sections"]["phrase"]["events"] = json!([
            {"kind":"articulation","instrument":"part","name":"open","at":{"bar":1,"step":1},"duration_quarters":1},
            {"kind":"articulation","instrument":"part","name":"mute","at":{"bar":1,"step":5},"duration_quarters":1}
        ]);
        let plan = compile_document(&doc);
        assert_eq!(
            key_switches(&plan),
            [
                (0, 27, true),
                (beat, 27, false),
                (beat, 26, true),
                (2 * beat, 24, true)
            ]
        );

        doc["sections"]["phrase"]["events"] = json!([
            {"kind":"articulation","instrument":"part","name":"mute","at":{"bar":1,"step":1},"duration_quarters":1},
            {"kind":"articulation","instrument":"part","name":"open","at":{"bar":1,"step":5},"duration_quarters":1}
        ]);
        let plan = compile_document(&doc);
        assert_eq!(
            key_switches(&plan),
            [(0, 26, true), (beat, 27, true), (2 * beat, 27, false)],
            "an adjacent hold replaces the latch selection at the boundary"
        );

        doc["sections"]["phrase"]["events"] = json!([
            {"kind":"articulation","instrument":"part","name":"expression","at":{"bar":1,"step":1},"duration_quarters":1},
            {"kind":"articulation","instrument":"part","name":"swell","at":{"bar":1,"step":5},"duration_quarters":1}
        ]);
        let plan = compile_document(&doc);
        assert_eq!(
            controller_values(&plan),
            [(0, 96), (beat, 32), (2 * beat, 0)]
        );

        doc["sections"]["phrase"]["events"] = json!([
            {"kind":"articulation","instrument":"part","name":"mute","at":{"bar":1,"step":1},"duration_quarters":1},
            {"kind":"articulation","instrument":"part","name":"expression","at":{"bar":1,"step":13},"duration_quarters":1}
        ]);
        let plan = compile_document(&doc);
        assert_eq!(key_switches(&plan), [(0, 26, true), (beat, 24, true)]);
        assert_eq!(controller_values(&plan), [(3 * beat, 96), (4 * beat, 64)]);

        doc["sections"]["phrase"]["events"] = json!([
            {"kind":"articulation","instrument":"part","name":"open","at":{"bar":1,"step":1},"duration_quarters":"63/64"},
            {"kind":"articulation","instrument":"part","name":"closed","at":{"bar":1,"offset_quarters":1},"duration_quarters":1}
        ]);
        let plan = compile_document(&doc);
        let short_beat = u64::from(plan.ticks_per_beat);
        let short_gap = short_beat * 63 / 64;
        assert_eq!(
            key_switches(&plan),
            [
                (0, 27, true),
                (short_gap, 27, false),
                (short_gap, 28, true),
                (2 * short_beat, 28, false)
            ],
            "a short gap delays the next keyswitch until the preceding interval ends"
        );
        assert!(key_switches(&plan)[2].0 < short_beat);
        assert!(plan.lanes.iter().any(|lane| {
            lane.pattern.events.iter().any(
                |event| matches!(event, MusicalEvent::Note { tick, .. } if *tick == short_beat),
            )
        }));

        doc["sections"]["phrase"]["events"] = json!([
            {"kind":"articulation","instrument":"part","name":"open","at":{"bar":1,"step":1},"duration_quarters":"31/32"},
            {"kind":"articulation","instrument":"part","name":"closed","at":{"bar":1,"offset_quarters":1},"duration_quarters":1}
        ]);
        let plan = compile_document(&doc);
        let second_beat = u64::from(plan.ticks_per_beat);
        let one_thirty_second_gap = second_beat - second_beat / 32;
        assert_eq!(
            key_switches(&plan),
            [
                (0, 27, true),
                (one_thirty_second_gap, 27, false),
                (one_thirty_second_gap, 28, true),
                (2 * second_beat, 28, false)
            ],
            "a gap of one thirty-second keeps the normal anticipation"
        );

        let mut forward_doc = doc.clone();
        forward_doc["sections"]["phrase"]["events"] = json!([
            {"kind":"articulation","instrument":"part","name":"open","at":{"bar":1,"offset_quarters":1},"duration_quarters":1},
            {"kind":"articulation","instrument":"part","name":"mute","at":{"bar":1,"step":1},"duration_quarters":"63/64"}
        ]);
        let forward = compile_document(&forward_doc);
        let forward_beat = u64::from(forward.ticks_per_beat);
        let transition_tick = forward_beat * 63 / 64;
        assert_eq!(
            key_switches(&forward),
            [
                (0, 26, true),
                (transition_tick, 24, true),
                (transition_tick, 27, true),
                (2 * forward_beat, 27, false)
            ],
            "a latch default is restored before the following selection at the same tick"
        );

        let mut reverse_doc = doc.clone();
        reverse_doc["sections"]["phrase"]["events"] = json!([
            {"kind":"articulation","instrument":"part","name":"mute","at":{"bar":1,"step":1},"duration_quarters":"63/64"},
            {"kind":"articulation","instrument":"part","name":"open","at":{"bar":1,"offset_quarters":1},"duration_quarters":1}
        ]);
        let reverse = compile_document(&reverse_doc);
        assert_eq!(
            key_switches(&reverse),
            key_switches(&forward),
            "YAML event order does not decide the control order"
        );
    }

    #[test]
    fn performance_control_provenance_uses_the_declaration_not_the_lead_tick() {
        let mut doc = document();
        doc["form"] = json!([
            {"section":"phrase","bars":1,"tonic":"C","scale":"ionian"},
            {"section":"chorus","bars":1,"tonic":"C","scale":"ionian"},
            {"section":"phrase","bars":1,"tonic":"C","scale":"ionian"}
        ]);
        doc["sections"]["chorus"] =
            json!({"lines":{"main":{"instrument":"part","melody":"phrase"}}});
        doc["instruments"]["part"] = json!({
            "source": {
                "vst3": {"plugin": "Synth"},
                "articulations": {
                    "open": {"keyswitch": 27, "mode": "hold"},
                    "default": {"keyswitch": 24, "mode": "latch"}
                }
            }
        });
        doc["sections"]["phrase"]["events"] = json!([
            {"kind":"articulation","instrument":"part","name":"open","at":{"bar":1,"step":1},"duration_quarters":4},
            {"kind":"cc","instrument":"part","number":11,"value":96,"at":{"bar":1,"step":5}}
        ]);
        let plan = compile(&yaml(&doc)).unwrap();
        let starts: Vec<_> = plan
            .performance_controls
            .iter()
            .filter(|control| {
                matches!(
                    control.kind,
                    PerformanceControlKind::KeySwitch { down: true, .. }
                )
            })
            .collect();
        assert_eq!(starts.len(), 2);
        for (index, control) in starts.iter().enumerate() {
            assert_eq!(control.section, "phrase");
            assert_eq!(control.occurrence, index + 1);
            assert_eq!(control.bar, 1);
            assert_eq!(control.step, "1");
        }
        assert!(starts[1].tick < plan.sections[2].start_tick);
        let release = plan
            .performance_controls
            .iter()
            .rev()
            .find(|control| {
                matches!(
                    control.kind,
                    PerformanceControlKind::KeySwitch { down: false, .. }
                )
            })
            .expect("terminal hold release");
        assert_eq!(release.occurrence, 2);
        assert_eq!(release.tick, plan.length_ticks);

        let cc = plan
            .performance_controls
            .iter()
            .filter(|control| {
                matches!(
                    control.kind,
                    PerformanceControlKind::ControlChange {
                        number: 11,
                        value: 96
                    }
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(cc.len(), 2);
        assert_eq!(cc[0].occurrence, 1);
        assert_eq!(cc[1].occurrence, 2);
        assert_eq!(
            cc[1].tick,
            plan.sections[2].start_tick + u64::from(plan.ticks_per_beat)
        );

        let phrase_occurrences = plan.lanes[0]
            .sources
            .iter()
            .filter(|source| source.section == "phrase")
            .map(|source| source.occurrence)
            .collect::<Vec<_>>();
        assert_eq!(phrase_occurrences.first(), Some(&1));
        assert_eq!(phrase_occurrences.last(), Some(&2));
        assert!(!phrase_occurrences.contains(&3));
        assert!(
            plan.lanes[0]
                .sources
                .iter()
                .any(|source| { source.section == "chorus" && source.occurrence == 1 })
        );

        doc["form"] = json!([
            {"section":"phrase","bars":1,"tonic":"C","scale":"ionian"},
            {"section":"phrase","bars":1,"tonic":"C","scale":"ionian"}
        ]);
        doc["instruments"]["part"]["source"]["articulations"]["expression"] =
            json!({"cc":{"number":11,"value":96,"reset":64}});
        doc["sections"]["phrase"]["events"] = json!([
            {"kind":"articulation","instrument":"part","name":"expression","at":{"bar":1,"step":1},"duration_quarters":4}
        ]);
        let repeated = compile(&yaml(&doc)).unwrap();
        assert_eq!(
            repeated
                .performance_controls
                .iter()
                .filter(|control| matches!(
                    control.kind,
                    PerformanceControlKind::ControlChange {
                        number: 11,
                        value: 96
                    }
                ))
                .map(|control| control.occurrence)
                .collect::<Vec<_>>(),
            [1, 2]
        );
    }

    #[test]
    fn production_source_preserves_musical_lanes_and_original_locations() {
        let mut doc = document();
        doc["instruments"]["part"] = json!({"source":{"vst3":{"plugin":"Synth"}}});
        let text = yaml(&doc);
        let plan = compile(&text).unwrap();
        assert_eq!(plan.lanes[0].id, "part");
        assert_eq!(plan.production_sources["part"].vst3.plugin, "Synth");
        assert_eq!(
            plan.instruments["part"]["source"]["vst3"]["plugin"],
            "Synth"
        );

        doc["instruments"]["part"]["source"]["vst3"]["params"] = json!({"Mix": 1.5});
        let error = compile(&yaml(&doc)).unwrap_err();
        assert_eq!(error.path, "instruments.part.source.vst3.params.Mix");
        assert!(error.detail["line"].as_u64().unwrap() > 0);
    }

    #[test]
    fn kits_resolve_members_and_reject_inconsistent_declarations() {
        let mut doc = document();
        doc["kits"] = json!({"drums":{"source":{"use":"drum-kit"}}});
        assert_eq!(
            compile(&yaml(&doc)).unwrap_err().path,
            "kits.drums.source.use"
        );
        doc["kits"] = json!({"drums":{"source":{"vst3":{"plugin":"drum-kit"}}}});
        doc["instruments"]["kick"] = json!({"kit":"drums", "trigger_note_midi":36});
        let plan = compile(&yaml(&doc)).unwrap();
        assert_eq!(plan.kit_members["kick"], "drums");
        assert_eq!(plan.kits["drums"].source.vst3.plugin, "drum-kit");
        assert!(plan.kits["drums"].effects.is_empty());

        doc["sections"]["phrase"]["events"] =
            json!([{"kind":"hit", "instrument":"kick", "at":{"bar":1,"step":1}}]);
        assert!(compile(&yaml(&doc)).is_ok());
        doc["sections"]["phrase"]["part_gains"] = json!({"kick":-1});
        assert_eq!(
            compile(&yaml(&doc)).unwrap_err().path,
            "sections.phrase.part_gains.kick"
        );
        doc["sections"]["phrase"]
            .as_object_mut()
            .unwrap()
            .remove("part_gains");
        doc["sections"]["phrase"]["lines"]["main"]["instrument"] = json!("kick");
        assert!(
            compile(&yaml(&doc))
                .unwrap_err()
                .message
                .contains("trigger notes")
        );
        doc["sections"]["phrase"]["lines"]["main"]["instrument"] = json!("part");
        for event in [
            json!({"kind":"mod_wheel", "instrument":"kick", "value":0, "at":{"bar":1,"step":1}}),
            json!({"kind":"sustain_pedal", "instrument":"kick", "down":true, "at":{"bar":1,"step":1}}),
        ] {
            doc["sections"]["phrase"]["events"] = json!([event]);
            let error = compile(&yaml(&doc)).unwrap_err();
            assert_eq!(error.path, "sections.phrase.events[0]");
            assert!(
                error
                    .message
                    .contains("VST3 instruments support only note, articulation, and cc")
            );
        }
        doc["sections"]["phrase"]["events"] =
            json!([{"kind":"hit", "instrument":"kick", "at":{"bar":1,"step":1}}]);

        doc["instruments"]["kick"]["kit"] = json!("missing");
        assert_eq!(
            compile(&yaml(&doc)).unwrap_err().path,
            "instruments.kick.kit"
        );
        doc["instruments"]["kick"]["kit"] = json!("drums");
        doc["instruments"]["kick"]["effects"] = json!([]);
        assert_eq!(
            compile(&yaml(&doc)).unwrap_err().path,
            "instruments.kick.effects"
        );
    }

    #[test]
    fn unimplemented_extensions_are_rejected_with_their_source_position() {
        let error = compile(EXTENSION_SCORE).expect_err("extensions are not implemented");
        assert_eq!(error.path, "lyrics");
        assert!(error.message.contains("lyrics"));
        let detail = &error.detail;
        assert_eq!(detail["kind"], "notImplemented");
        assert_eq!(detail["path"], "lyrics");
        assert!(detail["line"].as_u64().expect("line") > 0);
        assert!(detail["column"].as_u64().expect("column") > 0);

        let mut document = extension_document();
        document.as_object_mut().unwrap().remove("kits");
        assert_eq!(compile(&document.to_string()).unwrap_err().path, "lyrics");
        document.as_object_mut().unwrap().remove("lyrics");
        document.as_object_mut().unwrap().remove("mix");

        let lead = document["instruments"]["lead"].as_object_mut().unwrap();
        lead.remove("source");
        document["instruments"]["lead"]
            .as_object_mut()
            .unwrap()
            .remove("effects");
        document["instruments"]["bass"]
            .as_object_mut()
            .unwrap()
            .remove("kit");
        document["instruments"]["take"]
            .as_object_mut()
            .unwrap()
            .remove("audio");
        document["sections"]["verse"]
            .as_object_mut()
            .unwrap()
            .remove("audio_clips");
        assert_eq!(
            compile(&document.to_string()).unwrap_err().path,
            "sections.verse.lines.main.lyrics"
        );
        document["sections"]["verse"]["lines"]["main"]
            .as_object_mut()
            .unwrap()
            .remove("lyrics");
        let events = document["sections"]["verse"]["events"]
            .as_array_mut()
            .unwrap();
        events.remove(0);
        events.remove(0);
        for _ in 0..3 {
            assert_eq!(
                compile(&document.to_string()).unwrap_err().path,
                "sections.verse.events[0]"
            );
            document["sections"]["verse"]["events"]
                .as_array_mut()
                .unwrap()
                .remove(0);
        }
    }

    #[test]
    fn audio_instruments_cannot_be_played_or_combined_with_a_source() {
        let mut doc = document();
        doc["instruments"]["take"] = json!({"audio":true});
        let plan = compile(&yaml(&doc)).unwrap();
        assert!(plan.audio_instruments.contains("take"));
        doc["instruments"]["take"]["preset"] = json!("piano");
        assert_eq!(
            compile(&yaml(&doc)).unwrap_err().path,
            "instruments.take.preset"
        );
        doc["instruments"]["take"]
            .as_object_mut()
            .unwrap()
            .remove("preset");
        doc["sections"]["phrase"]["lines"]["main"]["instrument"] = json!("take");
        assert!(
            compile(&yaml(&doc))
                .unwrap_err()
                .message
                .contains("cannot receive performance events")
        );
    }

    #[test]
    fn audio_clips_resolve_in_each_section_occurrence_with_exact_positions() {
        let mut doc = document();
        doc["instruments"]["take"] = json!({"audio":true});
        doc["sections"]["phrase"]["audio_clips"] = json!([{
            "id":"rain", "instrument":"take", "file":"audio/rain.wav",
            "at":{"bar":1,"offset_quarters":"1/7"}, "duration_seconds":3,
            "fade_in_seconds":0.5
        }]);
        let occurrence = doc["form"][0].clone();
        doc["form"].as_array_mut().unwrap().push(occurrence);
        let plan = compile(&yaml(&doc)).unwrap();
        assert_eq!(plan.sections.len(), 2);
        assert_eq!(plan.ticks_per_beat % 7, 0);
        assert_eq!(plan.audio_clips["phrase"][0].id, "rain");
        doc["sections"]["phrase"]["audio_clips"][0]["at"]["offset_quarters"] = json!("4");
        assert_eq!(
            compile(&yaml(&doc)).unwrap_err().path,
            "sections.phrase.audio_clips[0].at"
        );
        doc["sections"]["phrase"]["audio_clips"][0]["instrument"] = json!("part");
        assert_eq!(
            compile(&yaml(&doc)).unwrap_err().path,
            "sections.phrase.audio_clips[0].instrument"
        );
    }

    #[test]
    fn mix_routes_and_automation_resolve_against_the_score() {
        let mut doc = document();
        doc["instruments"]["part"]["source"] = json!({"vst3":{"plugin":"Synth"}});
        doc["instruments"]["part"]["effects"] =
            json!([{"id":"duck", "vst3":{"plugin":"compressor"}}]);
        doc["instruments"]["kick"] = json!({"kit":"drums", "trigger_note_midi":36});
        doc["kits"] = json!({"drums":{"source":{"vst3":{"plugin":"drum-kit"}}}});
        doc["mix"] = json!({
            "buses":{"rhythm":{"kind":"group"},"room":{"kind":"return"}},
            "tracks":{"part":{"output":"rhythm", "sends":{"room":-18}},"drums":{"gain_db":-2}},
            "sidechain":[{"from":"drums", "to":{"instrument":"part", "effect":"duck"}}],
            "automation":[{"target":{"source":"part", "parameter":"Cutoff"},"section":"phrase", "points":[{"at":{"bar":1,"offset_quarters":"1/7"},"value":0.5}]}]
        });
        let plan = compile(&yaml(&doc)).unwrap();
        let mix = plan.mix.unwrap();
        assert_eq!(mix.tracks.len(), 2);
        assert_eq!(mix.buses.len(), 2);
        assert_eq!(mix.sidechain.len(), 1);
        assert_eq!(mix.automation.len(), 1);
        assert_eq!(plan.ticks_per_beat % 7, 0);

        doc["mix"]["tracks"]["part"]["output"] = json!("room");
        assert_eq!(
            compile(&yaml(&doc)).unwrap_err().path,
            "mix.tracks.part.output"
        );
        doc["mix"]["tracks"]["part"]["output"] = json!("rhythm");
        doc["mix"]["sidechain"][0]["to"]["effect"] = json!("missing");
        assert_eq!(
            compile(&yaml(&doc)).unwrap_err().path,
            "mix.sidechain[0].to"
        );
        doc["mix"]["sidechain"][0]["to"]["effect"] = json!("duck");
        doc["mix"]["automation"][0]["occurrence"] = json!(2);
        assert_eq!(
            compile(&yaml(&doc)).unwrap_err().path,
            "mix.automation[0].occurrence"
        );
    }

    #[test]
    fn ducking_dips_the_track_gain_at_each_trigger_note() {
        let mut doc = document();
        doc["instruments"]["part"]["gain_db"] = json!(-3);
        doc["instruments"]["kick"] = json!({"kit":"drums", "trigger_note_midi":36});
        doc["kits"] = json!({"drums":{"source":{"vst3":{"plugin":"drum-kit"}}}});
        doc["drums"] = json!({"beat":{"parts":{"kick":"x...x..........."}}});
        doc["sections"]["phrase"]["drums"] = json!("beat");
        doc["mix"] = json!({"ducking":[
            {"from":"kick", "to":"part", "depth_db":-6, "release_quarters":"1/2"}
        ]});
        let points = |doc: &serde_json::Value| {
            let plan = compile(&yaml(doc)).unwrap();
            let lane = &plan.mix.as_ref().unwrap().automation[0];
            lane.points
                .iter()
                .map(|point| {
                    let production::ParameterValue::Normalized(value) = point.value else {
                        panic!("ducking writes dB values");
                    };
                    (plan.position_tick(&plan.sections[0], &point.at), value)
                })
                .collect::<Vec<_>>()
        };

        assert_eq!(
            points(&doc),
            [
                (0, -9.0),
                (240, -3.0),
                (479, -3.0),
                (480, -9.0),
                (720, -3.0)
            ]
        );
        doc["mix"]["ducking"]
            .as_array_mut()
            .unwrap()
            .push(json!({"from":"kick", "to":"part", "section":"phrase", "depth_db":-2, "release_quarters":"1/2"}));
        assert_eq!(points(&doc)[0], (0, -5.0));

        // A release that completes at the next trigger still recovers before it dips again.
        doc["mix"]["ducking"] =
            json!([{"from":"kick", "to":"part", "depth_db":-6, "release_quarters":"1"}]);
        let overlapping = points(&doc);
        assert_eq!(
            overlapping
                .iter()
                .map(|(tick, _)| *tick)
                .collect::<Vec<_>>(),
            [0, 479, 480, 960]
        );
        assert!((-9.0..-3.0).contains(&overlapping[1].1));
        assert_eq!(overlapping[2], (480, -9.0));
        assert_eq!(overlapping[3], (960, -3.0));

        // The base is the track gain, so line and placement gains move the curve with it.
        doc["mix"]["ducking"] =
            json!([{"from":"kick", "to":"part", "depth_db":-6, "release_quarters":"1/2"}]);
        doc["sections"]["phrase"]["lines"]["main"]["gain_db"] = json!(-4);
        assert_eq!(
            points(&doc),
            [
                (0, -13.0),
                (240, -7.0),
                (479, -7.0),
                (480, -13.0),
                (720, -7.0)
            ]
        );

        // One curve cannot carry the different gain of each lane.
        doc["sections"]["phrase"]["lines"]["alt"] =
            json!({"instrument":"part", "melody":"phrase", "gain_db":0});
        let error = compile(&yaml(&doc)).unwrap_err();
        assert_eq!(error.path, "mix.ducking[0].to");
        assert_eq!(error.message, "ducking target has multiple gain lanes");
        doc["sections"]["phrase"]["lines"]
            .as_object_mut()
            .unwrap()
            .remove("alt");

        doc["mix"]["automation"] = json!([{"target":{"instrument":"part", "parameter":"volume"},"section":"phrase", "points":[{"at":{"bar":1,"step":1},"value":-1}]}]);
        assert_eq!(compile(&yaml(&doc)).unwrap_err().path, "mix.ducking[0].to");
    }

    #[test]
    fn sound_and_section_notes_are_display_metadata() {
        let mut doc = document();
        doc["instruments"]["part"] = json!({"external": true, "sound": "Round finger bass"});
        doc["sections"]["phrase"]["notes"] = json!("The phrase introduces the bass.");
        let with_metadata = compile(&doc.to_string()).expect("display metadata compiles");
        doc["instruments"]["part"] = json!({"external": true});
        doc["sections"]["phrase"]
            .as_object_mut()
            .expect("section")
            .remove("notes");
        let without_metadata = compile(&doc.to_string()).expect("Score compiles");

        assert_eq!(
            serde_json::to_value(&with_metadata.lanes[0].pattern.events).unwrap(),
            serde_json::to_value(&without_metadata.lanes[0].pattern.events).unwrap()
        );
        assert_eq!(with_metadata.length_ticks, without_metadata.length_ticks);

        doc["instruments"]["part"]["sound"] = json!(7);
        assert_eq!(
            compile(&doc.to_string()).unwrap_err().path,
            "instruments.part.sound"
        );
        doc["instruments"]["part"]["sound"] = json!("bass");
        doc["sections"]["phrase"]["notes"] = json!(["not", "text"]);
        assert_eq!(
            compile(&doc.to_string()).unwrap_err().path,
            "sections.phrase.notes"
        );
    }

    #[test]
    fn unknown_instrument_keys_and_event_kinds_remain_errors() {
        let mut doc = document();
        doc["instruments"]["part"]["voices"] = json!(8);
        assert_eq!(
            compile(&doc.to_string()).unwrap_err().path,
            "instruments.part.voices"
        );

        let mut doc = document();
        doc["sections"]["phrase"]["events"] = json!([{"kind": "glissando", "instrument": "part", "value": 1, "at": {"bar": 1, "step": 1}}]);
        assert_eq!(
            compile(&doc.to_string()).unwrap_err().path,
            "sections.phrase.events[0].kind"
        );
    }

    #[test]
    fn shared_extension_fixture_expands_to_the_same_music_without_extensions() {
        let mut document = extension_document();
        let object = document.as_object_mut().expect("fixture mapping");
        for key in ["kits", "lyrics", "mix"] {
            object.remove(key);
        }
        let instruments = object["instruments"].as_object_mut().unwrap();
        instruments.remove("take");
        for spec in instruments.values_mut() {
            for key in ["source", "effects", "kit"] {
                spec.as_object_mut().unwrap().remove(key);
            }
        }
        let verse = object["sections"]["verse"].as_object_mut().unwrap();
        for key in ["audio_clips", "events", "chords", "notes"] {
            verse.remove(key);
        }
        verse["lines"]["main"]
            .as_object_mut()
            .unwrap()
            .remove("lyrics");
        let plan = compile(&document.to_string()).expect("extension-free fixture compiles");
        let notes = plan
            .lanes
            .iter()
            .filter(|lane| lane.id == "lead")
            .flat_map(|lane| &lane.pattern.events)
            .filter_map(|event| match event {
                MusicalEvent::Note {
                    tick,
                    duration_ticks,
                    note,
                    velocity,
                } => Some((*tick, *duration_ticks, *note, *velocity)),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(
            notes,
            [
                (0, 480, 60, 100),
                (480, 480, 64, 100),
                (960, 480, 67, 100),
                (1440, 480, 72, 100)
            ]
        );
        assert_eq!(plan.length_ticks, 1920);
    }
}
