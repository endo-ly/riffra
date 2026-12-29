mod drums;
pub(crate) mod emit;
mod lower;
mod parse;
pub(crate) mod production;
mod resolve;
pub mod spec;
pub mod syntax;
pub(crate) mod time;

use std::collections::BTreeMap;

use num_traits::ToPrimitive;
use riffra_core::KeySwitchMode;
use serde::Serialize;
use serde_json::Value;

use time::q;

/// Musical events and tempo/meter changes on a tick timeline.
#[derive(Debug, Clone, Serialize)]
pub struct PerformanceEvents {
    pub(crate) name: Option<String>,
    pub ticks_per_beat: u16,
    pub length_ticks: u64,
    pub(crate) tempo_changes: Vec<TempoChange>,
    pub(crate) time_signature_changes: Vec<MeterChange>,
    pub(crate) events: Vec<MusicalEvent>,
}

/// Tempo beginning at a musical tick.
#[derive(Debug, Clone, Copy, Serialize)]
pub(crate) struct TempoChange {
    pub(crate) tick: u64,
    pub(crate) bpm: f64,
}

/// Time signature beginning at a musical tick.
#[derive(Debug, Clone, Copy, Serialize)]
pub(crate) struct MeterChange {
    pub(crate) tick: u64,
    pub(crate) numerator: u8,
    pub(crate) denominator: u8,
}

/// A note or performance control expressed in musical ticks.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(crate) enum MusicalEvent {
    Note {
        tick: u64,
        duration_ticks: u64,
        note: u8,
        velocity: u8,
    },
    SustainPedal {
        tick: u64,
        down: bool,
    },
    PitchBend {
        tick: u64,
        value: f32,
    },
    ModWheel {
        tick: u64,
        value: f32,
    },
    Aftertouch {
        tick: u64,
        value: f32,
    },
    ParameterChange {
        tick: u64,
        parameter: String,
        native_value: f32,
    },
    ParameterRamp {
        tick: u64,
        duration_ticks: u64,
        parameter: String,
        from_value: f32,
        to_value: f32,
    },
}

type Result<T> = std::result::Result<T, Error>;

/// A known Score extension that Riffra does not execute yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Extension {
    Lyrics,
    PartLyrics,
    Breath,
    VoiceDynamics,
    VoiceStyle,
}

impl Extension {
    const fn label(self) -> &'static str {
        match self {
            Self::Lyrics => "lyrics",
            Self::PartLyrics => "part lyrics",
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
pub struct Error {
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
    /// Places an error raised while reading one `bar` of the scalar at `path`,
    /// where the bar starts at `offset`.
    fn in_bar(mut self, path: &str, offset: usize, bar: &str) -> Self {
        let context = self.context.get_or_insert_with(Box::default);
        if context.token_location.is_none() {
            // A folded scalar breaks lines between words, so only a word can be
            // found in the source text.
            let word = bar.split_whitespace().next().unwrap_or_default();
            context.token_location = Some((bar.len() - bar.trim_start().len(), word.to_owned()));
            self.actual = Some(Box::new(Value::String(bar.trim().to_owned())));
        }
        if let Some((start, _)) = &mut context.token_location {
            *start += offset;
        }
        self.at(path)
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
pub struct Occurrence {
    pub(crate) section: String,
    pub(crate) bars: usize,
    pub tonic: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scale: Option<String>,
    pub(crate) start_tick: u64,
    pub(crate) end_tick: u64,
    pub(crate) bpm: f64,
    pub(crate) meter: String,
    pub(crate) chords: Vec<ChordChange>,
    pub(crate) bar_start_ticks: Vec<u64>,
    pub(crate) bar_end_ticks: Vec<u64>,
}

/// A non-fatal Score diagnostic (for example a velocity clamped to 1..127).
#[derive(Debug, Clone, Serialize)]
pub struct ScoreWarning {
    pub(crate) path: String,
    pub(crate) message: String,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct ChordChange {
    pub(crate) tick: u64,
    pub(crate) chord: String,
}

#[derive(Debug, Clone)]
pub struct ScoreLane {
    pub id: String,
    pub(crate) gain_db: f64,
    pub(crate) pattern: PerformanceEvents,
    pub sources: Vec<EventSource>,
}

/// A logical VST3 performance control expanded to an absolute musical tick.
#[derive(Debug, Clone)]
pub struct PerformanceControl {
    pub(crate) source: String,
    pub(crate) tick: u64,
    pub at_quarters: String,
    pub(crate) kind: PerformanceControlKind,
    /// Position among the controls of one tick; the ends of earlier controls come first.
    pub(crate) sort_order: u8,
    pub(crate) path: String,
    pub(crate) section: String,
    pub(crate) occurrence: usize,
    pub(crate) bar: usize,
    pub(crate) step: String,
    pub(crate) line: usize,
    pub(crate) column: usize,
    pub(crate) token_offset: Option<usize>,
    pub(crate) spelling: Option<String>,
}

impl PerformanceControl {
    /// Whether this control finishes an earlier one rather than starting a new value.
    pub(crate) fn ends_earlier_control(&self) -> bool {
        self.sort_order < 2
    }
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
pub struct EventSource {
    pub(crate) path: String,
    #[serde(skip_serializing)]
    pub trigger: bool,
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
pub struct ScorePlan {
    source: Source,
    pub title: String,
    pub instruments: serde_json::Map<String, Value>,
    pub production_sources: BTreeMap<String, production::SourceSpec>,
    pub production_effects: BTreeMap<String, Vec<production::EffectSpec>>,
    pub kits: BTreeMap<String, production::KitSpec>,
    pub kit_members: BTreeMap<String, String>,
    pub audio_instruments: std::collections::BTreeSet<String>,
    pub audio_clips: BTreeMap<String, Vec<production::AudioClipSpec>>,
    pub mix: Option<production::mix::Mix>,
    pub(crate) automation: Vec<production::automation::AutomationLane>,
    pub lanes: Vec<ScoreLane>,
    pub performance_controls: Vec<PerformanceControl>,
    pub sections: Vec<Occurrence>,
    pub length_ticks: u64,
    pub ticks_per_beat: u16,
    pub master: Option<Value>,
    pub fade_out_seconds: f64,
    pub timeline: PerformanceEvents,
    pub warnings: Vec<ScoreWarning>,
}

impl ScorePlan {
    /// Resolve source metadata for a diagnostic at a score field path.
    pub fn source_detail(&self, path: &str, message: &str) -> Value {
        *Error::new(path, message).locate(&self.source).detail
    }

    /// Resolve source metadata for a diagnostic at the text of an automation point.
    pub(crate) fn point_detail(
        &self,
        source: &production::automation::PointSource,
        message: &str,
    ) -> Value {
        *source.error(message).locate(&self.source).detail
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

/// Parse, validate, and expand Score YAML into a musical plan.
///
/// # Errors
/// Returns a source-located error for invalid syntax, structure, or musical content.
pub fn compile(text: &str) -> Result<ScorePlan> {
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
        let mut sources = BTreeMap::new();
        let mut effects = BTreeMap::new();
        let kits = view
            .as_object_mut()
            .and_then(|root| root.remove("kits"))
            .map(|value| production::parse_kits(&value))
            .transpose()?
            .unwrap_or_default();
        let (mix, automation) = view
            .as_object_mut()
            .and_then(|root| root.remove("mix"))
            .map(|value| production::mix::parse(&value, &kits))
            .transpose()?
            .unzip();
        let automation = automation.unwrap_or_default();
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
        additional_times.extend(
            automation
                .iter()
                .flat_map(|declaration| declaration.offsets().cloned()),
        );
        if let Some(mix) = &mix {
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
        validate_kit_performance(&plan)?;
        production::mix::validate(&plan)?;
        plan.automation = production::automation::lanes(&plan, automation)?;
        plan.automation
            .extend(production::mix::ducking_lanes(&plan)?);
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
                    (origin.line, origin.column) = source_location(
                        &origin.path,
                        origin.token_offset,
                        origin.spelling.as_deref(),
                        &source,
                        &sorted_indices,
                    );
                }
            }
            for control in &mut plan.performance_controls {
                (control.line, control.column) = source_location(
                    &control.path,
                    control.token_offset,
                    control.spelling.as_deref(),
                    &source,
                    &sorted_indices,
                );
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

fn source_location(
    path: &str,
    token_offset: Option<usize>,
    spelling: Option<&str>,
    source: &Source,
    sorted_indices: &[usize],
) -> (usize, usize) {
    token_offset
        .zip(spelling)
        .and_then(|(offset, token)| {
            source.token_location_with_indices(path, offset, token, sorted_indices)
        })
        .unwrap_or_else(|| source_line(path, source))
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

fn validate_kit_performance(plan: &ScorePlan) -> Result<()> {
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
            if let Some(parts) = section.get("parts").and_then(Value::as_object) {
                for (part, value) in parts {
                    if value.get("lyrics").is_some() {
                        sites.push((
                            Extension::PartLyrics,
                            format!("sections.{name}.parts.{part}.lyrics"),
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

pub(super) fn validate_gain_db(value: f64, path: &str) -> Result<f64> {
    if gain_linear(value).is_none_or(|gain| gain > f64::from(f32::MAX)) {
        return Err(Error::new(path, "gain exceeds the audio engine range"));
    }
    Ok(value)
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
        serde_json::json!({"meta":{"title":"Timing","bpm":120,"meter":"4/4","tuning":"12edo","reference_octave":4,"gate":1},"form":[{"section":"phrase","bars":1,"tonic":"C","scale":"ionian"}],"sections":{"phrase":{"parts":{"main":{"instrument":"part","phrase":"phrase"}}}},"phrases":{"phrase":["1 - - - | 3 - - - | 5 - - - | 1' - - -"]},"instruments":{"part":{"external":true}}})
    }

    #[test]
    fn phrase_events_preserve_enharmonic_spelling_on_the_exact_timeline() {
        let mut doc = document();
        doc["form"][0]["tonic"] = serde_json::json!("A");
        doc["form"][0]["scale"] = serde_json::json!("aeolian");
        doc["phrases"]["sharp"] = serde_json::json!(["#1:4"]);
        doc["phrases"]["flat"] = serde_json::json!(["b2:4"]);
        doc["sections"]["phrase"] = serde_json::json!({"events":[
            {"kind":"phrase","instrument":"part","phrase":"sharp","at":{"bar":1,"offset_quarters":"1/7"}},
            {"kind":"phrase","instrument":"part","phrase":"flat","at":{"bar":1,"offset_quarters":"2/7"}}
        ]});
        let plan = super::compile(&doc.to_string()).expect("exact phrase events");
        assert_eq!(plan.ticks_per_beat, 3360);
        let events = &plan.lanes[0].pattern.events;
        assert!(matches!(
            events[0],
            super::MusicalEvent::Note {
                tick: 480,
                duration_ticks: 3360,
                note: 70,
                ..
            }
        ));
        assert!(matches!(
            events[1],
            super::MusicalEvent::Note {
                tick: 960,
                duration_ticks: 3360,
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
        doc["sections"]["phrase"]["events"][0]["at"]["offset_quarters"] =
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
        doc["phrases"]["phrase"] = serde_json::json!(["[1 2 b3] | - - | . . | 4 - | 5 - | 1' -"]);
        doc["time_changes"] =
            serde_json::json!([{"at":{"bar":1,"offset_quarters":"1/3"},"bpm":90}]);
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
        doc["phrases"]["phrase"] = serde_json::json!(["1 - - - | - - - - | . . . ."]);
        let plan = super::compile(&doc.to_string()).expect("3/4 tie");
        assert!(matches!(
            plan.lanes[0].pattern.events[0],
            super::MusicalEvent::Note {
                duration_ticks: 480,
                ..
            }
        ));
        doc["form"][0]["last_bar_quarters"] = serde_json::json!("2");
        doc["phrases"]["phrase"] = serde_json::json!(["1 - - - | - - - -"]);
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
        let mut numbered = good.clone();
        numbered["sections"]["phrase#2"] = serde_json::json!({});
        let cases = [
            (unknown.to_string(), "meta.key"),
            (cycle.to_string(), "sections.unused"),
            (conflict.to_string(), "sections.phrase.events[1]"),
            (malformed.to_string(), "sections.phrase.events[0].down"),
            (numbered.to_string(), "sections.phrase#2"),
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
    fn phrase_diagnostics_follow_from_replace_and_use_source_tokens() {
        let diagnostic = |doc: &serde_json::Value, melody: &str, source_path: &str| {
            let mut doc = doc.clone();
            doc["meta"]["title"] = serde_json::json!("青い夜");
            doc["sections"]["phrase"]["parts"]["main"] = serde_json::json!({
                "instrument": "part",
                "phrase": melody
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
        inherited["phrases"]["source"] =
            serde_json::json!([". - - - | - - - - | - - - - | - - - -"]);
        inherited["phrases"]["from_copy"] = serde_json::json!({"from":"source"});
        diagnostic(&inherited, "from_copy", "phrases.source[0]");

        let mut replaced = document();
        replaced["phrases"]["base"] = serde_json::json!(["1 - - - | 3 - - - | 5 - - - | 1' - - -"]);
        replaced["phrases"]["replace_copy"] = serde_json::json!({
            "from":"base",
            "replace":{"1":". - - - | - - - - | - - - - | - - - -"}
        });
        diagnostic(&replaced, "replace_copy", "phrases.replace_copy.replace.1");

        let mut used = document();
        used["phrases"]["source"] = serde_json::json!([". - - - | - - - - | - - - - | - - - -"]);
        used["phrases"]["use_copy"] = serde_json::json!([{"use":"source","items":[1,1]}]);
        diagnostic(&used, "use_copy", "phrases.source[0]");
    }

    #[test]
    fn triggers_use_the_explicit_note_and_layer_with_flat_drums() {
        let mut doc = document();
        doc["sections"]["phrase"] = serde_json::json!({"events":[{"kind":"hit","instrument":"part","at":{"bar":1,"step":1}}]});
        let plan = super::compile(&doc.to_string()).expect("default trigger note");
        assert_eq!(plan.lanes[0].pattern.events.len(), 1);
        assert!(matches!(
            plan.lanes[0].pattern.events[0],
            super::MusicalEvent::Note { note: 60, .. }
        ));
        assert!(plan.lanes[0].sources[0].trigger);

        let mut doc = document();
        doc["instruments"]["part"]["trigger_note_midi"] = serde_json::json!(36);
        doc["sections"]["phrase"] = serde_json::json!({
            "drums": {"part": format!("x{}", ".".repeat(15))},
            "events": [{"kind":"hit","instrument":"part","velocity":120,"at":{"bar":1,"step":1}}]
        });
        let plan = super::compile(&doc.to_string()).expect("explicit trigger note");
        let notes: Vec<(u8, u8)> = plan.lanes[0]
            .pattern
            .events
            .iter()
            .filter_map(|event| match event {
                super::MusicalEvent::Note { note, velocity, .. } => Some((*note, *velocity)),
                _ => None,
            })
            .collect();
        assert_eq!(
            notes,
            [(36, 100), (36, 120)],
            "the drum hit and the explicit hit layer at the same tick"
        );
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
    fn sections_from_merges_parts_and_drums_key_by_key() {
        let mut doc = document();
        doc["instruments"]["kick"] = json!({"external":true,"trigger_note_midi":36});
        doc["instruments"]["hat"] = json!({"external":true,"trigger_note_midi":42});
        doc["phrases"]["other"] = json!(["5 - - - | 3 - - - | 1 - - - | 7 - - -"]);
        doc["sections"] = json!({
            "phrase": {"velocity":100,
                "parts":{"main":{"instrument":"part","phrase":"phrase"},"gone":{"instrument":"part","phrase":"other"}},
                "drums":{"kick":"x...|....|....|....","velocity":90}},
            "child": {"from":"phrase",
                "parts":{"main":{"instrument":"part","phrase":"other"},"gone":null},
                "drums":{"hat":format!("X{}", ".".repeat(15)),"velocity":100,"kick":null}}
        });
        doc["form"][0]["section"] = json!("child");
        let plan = compile(&yaml(&doc)).unwrap();
        assert_eq!(
            notes(&plan, "part").iter().map(|n| n.2).collect::<Vec<_>>(),
            [67, 64, 60, 71],
            "the child part replaces main and null deletes gone"
        );
        assert!(
            plan.lanes.iter().all(|lane| lane.id != "kick"),
            "null deletes the parent kick pattern"
        );
        assert_eq!(
            notes(&plan, "hat"),
            [(q(0, 1), q(1, 4), 42, 120)],
            "hat merges in and velocity 100 overrides the parent 90"
        );
    }

    #[test]
    fn child_section_velocity_null_clears_the_parent_velocity() {
        let mut doc = document();
        doc["sections"] = json!({
            "phrase": {"velocity":90, "parts":{"main":{"instrument":"part","phrase":"phrase"}}},
            "child": {"from":"phrase", "velocity":null}
        });
        doc["form"][0]["section"] = json!("child");
        let plan = compile(&yaml(&doc)).unwrap();
        assert!(
            notes(&plan, "part").iter().all(|note| note.3 == 100),
            "velocity null clears the parent 90 back to the default 100: {:?}",
            notes(&plan, "part")
        );
    }

    #[test]
    fn negative_relative_velocity_advises_quoting_it() {
        let mut doc = document();
        doc["sections"]["phrase"]["parts"]["main"]["velocity"] = json!(-18);
        let error = compile(&doc.to_string()).unwrap_err();
        assert_eq!(error.path, "sections.phrase.parts.main.velocity");
        assert_eq!(error.message, "quote relative velocity as \"-18\"");

        let mut doc = document();
        doc["sections"]["phrase"]["drums"] = json!({"velocity":-18,"part":"x"});
        let error = compile(&doc.to_string()).unwrap_err();
        assert_eq!(error.path, "sections.phrase.drums.velocity");
        assert_eq!(error.message, "quote relative velocity as \"-18\"");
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

    fn expression_document() -> Value {
        json!({
            "meta":{"title":"Expression", "bpm":120, "meter":"4/4", "tuning":"12edo", "gate":"1/2"},
            "form":[{"section":"a", "bars":1, "tonic":"C"}],
            "sections":{"a":{"parts":{"main":{"instrument":"lead", "phrase":"line"}}}},
            "phrases":{"line":["1@80~ 3@115~ 5 - | 6 - . . | . . . . | . . . ."]},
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
            invalid["phrases"]["line"] = json!([line]);
            assert!(compile(&invalid.to_string()).is_err());
        }
        let mut short_gate = doc;
        short_gate["instruments"]["lead"]["gate"] = json!("1/100");
        short_gate["phrases"]["line"] = json!(["1~ 3 . . | . . . . | . . . . | . . . ."]);
        let connected = notes(&compile(&short_gate.to_string()).unwrap(), "lead");
        assert!(connected[0].0.clone() + &connected[0].1 > connected[1].0);
        assert!(connected[0].0.clone() + &connected[0].1 < &connected[1].0 + &connected[1].1);
    }

    #[test]
    fn bass_chord_tone_tokens_follow_the_active_chord() {
        let mut doc = expression_document();
        doc["sections"]["a"] = json!({
            "chords": ["1:maj7"],
            "parts": {"main":{"instrument":"lead","phrase":"line","register":"bass"}}
        });
        doc["phrases"]["line"] = json!(["c1 c3 c5 c7 | . . . . | . . . . | . . . ."]);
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
    fn phrase_events_accept_chord_tone_pitch_tokens() {
        let mut doc = expression_document();
        doc["sections"]["a"] = json!({
            "chords": ["1:maj"],
            "events": [{"kind":"phrase","instrument":"lead","phrase":"line","at":{"bar":1,"step":1}}]
        });
        doc["phrases"]["line"] = json!(["c3:16"]);
        assert_eq!(
            notes(&compile(&doc.to_string()).unwrap(), "lead")
                .iter()
                .map(|note| note.2)
                .collect::<Vec<_>>(),
            [64]
        );
    }

    #[test]
    fn bass_chord_tone_root_must_fit_the_instrument_range() {
        let mut doc = expression_document();
        doc["sections"]["a"] = json!({
            "chords": ["1:maj"],
            "parts": {"main":{"instrument":"lead","phrase":"line","register":"bass"}}
        });
        doc["phrases"]["line"] = json!(["c1 . . . | . . . . | . . . . | . . . ."]);
        doc["instruments"]["lead"]["bass_floor_midi"] = json!(28);
        doc["instruments"]["lead"]["bass_ceiling_midi"] = json!(34);

        let error = compile(&doc.to_string()).expect_err("C2 exceeds the bass ceiling");

        assert_eq!(error.message, "bass range contains no matching pitch");
        assert_eq!(error.path, "phrases.line[0]");
    }

    #[test]
    fn swing_warps_all_grid_generators_but_keeps_explicit_events_and_tuplets() {
        let mut doc = expression_document();
        doc["meta"]["swing"] = json!({"subdivision":8,"ratio":"2/3"});
        doc["meta"]["gate"] = json!(1);
        doc["instruments"]["lead"]["gate"] = json!(1);
        doc["instruments"]["drum"] = json!({"external":true,"trigger_note_midi":36,"gate":"1/2"});
        doc["sections"]["a"]["drums"] = json!({"drum":"xxxx | .... | .... | ...."});
        doc["phrases"]["line"] = json!(["1 - 3 - | [1 2 3] | . . . . | . . . ."]);
        doc["phrases"]["fifth"] = json!(["5:2"]);
        doc["sections"]["a"]["events"] = json!([{"kind":"phrase","instrument":"lead","phrase":"fifth","at":{"bar":1,"offset_quarters":"1/2"}}]);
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
            doc["phrases"]["line"] = json!([pattern]);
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
        doc["phrases"]["line"] = json!(["1 - 3 - | . . . . | . . . . | . . . ."]);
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
    fn swing_warps_the_pedal_grid() {
        let mut doc = expression_document();
        doc["meta"]["swing"] = json!({"subdivision":16,"ratio":"2/3"});
        doc["instruments"]["lead"]["gate"] = json!(1);
        doc["sections"]["a"]["parts"]["main"]["pedal"] = json!(["pp-- ---- ---- ----"]);
        let plan = compile(&doc.to_string()).unwrap();
        let pedals: Vec<(Quarter, bool)> = plan.lanes[0]
            .pattern
            .events
            .iter()
            .filter_map(|event| match event {
                MusicalEvent::SustainPedal { tick, down } => Some((
                    q(
                        i64::try_from(*tick).unwrap(),
                        i64::from(plan.ticks_per_beat),
                    ),
                    *down,
                )),
                _ => None,
            })
            .collect();
        assert_eq!(
            pedals,
            [
                (q(0, 1), true),
                (q(29, 96), false),
                (q(1, 3), true),
                (q(127, 32), false)
            ],
            "the second press warps to 1/3, its repedal release precedes it by 1/32, and the part-end release precedes the end by 1/32"
        );
    }

    #[test]
    fn bar_conditions_select_drum_overrides() {
        let mut doc = expression_document();
        doc["form"] = json!([{"section":"a","bars":4,"tonic":"C"}]);
        doc["sections"]["a"] = json!({
        "chords":["1:maj","1:maj","1:maj","1:maj"],
        "drums":"beat"});
        doc["instruments"]["drum"] = json!({"external":true,"trigger_note_midi":36});
        doc["drums"] = json!({"beat":{"drum":"x...|....|....|....",
        "overrides":[{"when":{"even":true},"drum":"X...|....|....|...."}]}});
        let plan = compile(&doc.to_string()).unwrap();
        assert_eq!(
            notes(&plan, "drum")
                .iter()
                .map(|n| (n.0.clone(), n.2, n.3))
                .collect::<Vec<_>>(),
            [
                (q(0, 1), 36, 100),
                (q(4, 1), 36, 120),
                (q(8, 1), 36, 100),
                (q(12, 1), 36, 120)
            ]
        );
    }

    #[test]
    fn pattern_lengths_assertions_and_swing_share_the_section_timeline() {
        let mut doc = expression_document();
        let expected = notes(&compile(&doc.to_string()).unwrap(), "lead");
        doc["phrases"]["line"] = json!(["1@80~ 3@115~ 5:2 | 6:2 .:10"]);
        assert_eq!(notes(&compile(&doc.to_string()).unwrap(), "lead"), expected);

        doc["phrases"]["line"] = json!(["1 | .:15"]);
        let error = compile(&doc.to_string()).unwrap_err();
        assert_eq!(error.path, "phrases.line[0]");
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
        doc["phrases"]["line"] = json!(["1:18 3:14"]);
        let plan = compile(&doc.to_string()).unwrap();
        assert_eq!(
            notes(&plan, "lead"),
            [(q(0, 1), q(14, 3), 60, 100), (q(14, 3), q(10, 3), 64, 100)]
        );

        doc["meta"]["meter"] = json!("3/4");
        doc["form"][0]["bars"] = json!(1);
        doc["sections"]["a"]["parts"]["main"]["loop"] = json!(true);
        doc["phrases"]["line"] = json!(["[1 3]:6"]);
        let plan = compile(&doc.to_string()).unwrap();
        assert_eq!(
            notes(&plan, "lead")
                .iter()
                .map(|n| n.0.clone())
                .collect::<Vec<_>>(),
            [q(0, 1), q(5, 6), q(5, 3), q(7, 3)]
        );
        doc["phrases"]["line"] = json!(["[1 3] .:2"]);
        let error = compile(&doc.to_string()).unwrap_err();
        assert_eq!(error.path, "phrases.line[0]");
        assert_eq!(error.message, "tuplet must start at an interval boundary");
        doc["phrases"]["line"] = json!(["1:5"]);
        let error = compile(&doc.to_string()).unwrap_err();
        assert_eq!(error.path, "sections.a.parts.main");
        assert_eq!(
            error.message,
            "pattern length must match part length or divide it"
        );
    }

    #[test]
    fn phrase_items_preserve_references_replacement_lengths_and_pickups() {
        let mut doc = expression_document();
        doc["instruments"]["lead"]["gate"] = json!(1);
        doc["phrases"] = json!({"base":["1:8","3:8"],"changed":{"from":"base","replace":{"2":"5:8"}},"line":[{"use":"changed","items":[2,2]},{"use":"changed","items":[2,2]}]});
        assert_eq!(
            notes(&compile(&doc.to_string()).unwrap(), "lead"),
            [(q(0, 1), q(2, 1), 67, 100), (q(2, 1), q(2, 1), 67, 100)]
        );
        doc["phrases"]["changed"]["replace"]["2"] = json!("5:7");
        let error = compile(&doc.to_string()).unwrap_err();
        assert_eq!(error.path, "phrases.changed.replace.2");
        assert_eq!(
            error.message,
            "replacement item length must equal source length"
        );

        doc["phrases"]["changed"]["replace"]["2"] = json!("5:8");
        doc["phrases"]["line"] = json!([{"use":"changed","items":[2,2],"shift_steps":-2},".:8"]);
        doc["sections"]["a"]["events"] = json!([{ "kind":"phrase","instrument":"lead","phrase":"line","at":{"bar":1,"step":5} }]);
        doc["sections"]["a"]
            .as_object_mut()
            .unwrap()
            .remove("parts");
        assert_eq!(
            notes(&compile(&doc.to_string()).unwrap(), "lead"),
            [(q(1, 2), q(2, 1), 67, 100)]
        );
        doc["sections"]["a"]
            .as_object_mut()
            .unwrap()
            .remove("events");
        doc["sections"]["a"]["parts"] = json!({"main":{"instrument":"lead","phrase":"line"}});

        doc["form"] =
            json!([{"section":"intro","bars":1,"tonic":"C"},{"section":"a","bars":2,"tonic":"C"}]);
        doc["sections"]["intro"] = json!({});
        doc["sections"]["a"]["parts"]["main"]["loop"] = json!(true);
        doc["phrases"] = json!({"line":{"pickup_steps":3,"items":["5 6 7 || 1:16"]}});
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
        assert_eq!(error.path, "phrases.line.items[0]");
        assert_eq!(error.message, "phrase note begins before score");

        doc["phrases"]["line"]["items"] = json!(["5 6 7 || 1:16", "3:16"]);
        doc["sections"]["a"]["parts"]["main"]["slice_items"] = json!([2, 2]);
        assert_eq!(
            notes(&compile(&doc.to_string()).unwrap(), "lead"),
            [(q(0, 1), q(4, 1), 64, 100)]
        );
    }

    #[test]
    fn phrase_registers_tonic_overrides_and_chord_tones_resolve_pitch() {
        let mut doc = expression_document();
        doc["sections"]["a"]["chords"] = json!(["1:m7/5"]);
        doc["sections"]["a"]["parts"]["main"]["register"] = json!("bass");
        doc["phrases"]["line"] = json!({"relative_to":"chord_bass","items":["1:4 b3:4 c3:4 c7:4"]});
        assert_eq!(
            notes(&compile(&doc.to_string()).unwrap(), "lead")
                .iter()
                .map(|n| n.2)
                .collect::<Vec<_>>(),
            [31, 34, 39, 46]
        );
        doc["sections"]["a"]["parts"]["main"]["tonic"] = json!("D");
        let error = compile(&doc.to_string()).unwrap_err();
        assert_eq!(error.path, "sections.a.parts.main");
        assert_eq!(error.message, "tonic cannot override chord_bass material");
        doc["phrases"]["line"]["relative_to"] = json!("tonic");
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
        doc["phrases"]["line"] = json!(["1^!@110:4 3_:4 5:8"]);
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
        let mut intermediate = expression_document();
        intermediate["phrases"]["line"] = json!(["1:4 3:4 5:4 7:4"]);
        intermediate["sections"]["a"]["parts"]["main"]["velocity"] = json!("+40");
        intermediate["sections"]["a"]["events"] = json!([{"kind":"dynamics","instrument":"lead","at":{"bar":1,"step":1},"duration_quarters":4,"from":-20,"to":-20}]);
        let plan = compile(&intermediate.to_string()).unwrap();
        assert_eq!(
            notes(&plan, "lead")
                .iter()
                .map(|note| note.3)
                .collect::<Vec<_>>(),
            [120, 120, 120, 120],
            "100 + 40 - 20 combines before the single final clamp"
        );
        assert!(
            plan.warnings.is_empty(),
            "an intermediate over-127 sum brought back in range warns nothing: {:?}",
            plan.warnings
        );

        doc["sections"]["a"]["events"][0]["from"] = json!(10);
        let plan = compile(&doc.to_string()).unwrap();
        assert_eq!(
            notes(&plan, "lead")
                .iter()
                .map(|note| note.3)
                .collect::<Vec<_>>(),
            [127, 101, 100],
            "the synthesized sum clamps to 127 instead of failing"
        );
        assert_eq!(
            plan.warnings
                .iter()
                .map(|warning| (warning.path.as_str(), warning.message.as_str()))
                .collect::<Vec<_>>(),
            [("phrases.line[0]", "velocity 136 clamped to 127")]
        );

        let mut synthesized = document();
        synthesized["sections"]["phrase"]["parts"]["main"]["velocity"] = json!("+40");
        synthesized["instruments"]["part"]["trigger_note_midi"] = json!(36);
        synthesized["sections"]["phrase"]["drums"] =
            json!({"velocity": 30, "part": format!("g{}", ".".repeat(15))});
        let plan = compile(&synthesized.to_string()).unwrap();
        assert!(
            notes(&plan, "part")
                .iter()
                .filter(|note| note.2 != 36)
                .all(|note| note.3 == 127),
            "relative part velocity 100 + 40 clamps to 127"
        );
        assert!(
            notes(&plan, "part")
                .iter()
                .any(|note| note.2 == 36 && note.3 == 1),
            "ghost hit at 30 - 55 clamps to 1"
        );
        assert_eq!(
            plan.warnings
                .iter()
                .map(|warning| (warning.path.as_str(), warning.message.as_str()))
                .collect::<Vec<_>>(),
            [
                ("phrases.phrase[0]", "velocity 140 clamped to 127"),
                ("phrases.phrase[0]", "velocity 140 clamped to 127"),
                ("phrases.phrase[0]", "velocity 140 clamped to 127"),
                ("phrases.phrase[0]", "velocity 140 clamped to 127"),
                ("sections.phrase.drums.part", "velocity -25 clamped to 1"),
            ]
        );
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
    fn ramps_beyond_the_event_limit_are_rejected() {
        let mut doc = expression_document();
        doc["form"][0]["bars"] = 4_000.into();
        doc["sections"]["a"] = json!({"events":[{"kind":"automation","instrument":"lead","at":{"bar":1,"step":1},"duration_quarters":16_000,"control":"pitch_bend","from_value":0,"to_value":1}]});
        doc["instruments"]["lead"] = json!({"source":{"vst3":{"plugin":"Synth"}}});
        for control in ["pitch_bend", "cc:74"] {
            doc["sections"]["a"]["events"][0]["control"] = control.into();
            let error = compile(&doc.to_string()).unwrap_err();
            assert_eq!(error.message, "expanded score exceeds one million events");
        }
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
        assert_eq!(
            error.message,
            "conflicting controls target the same instrument and parameter"
        );
    }

    #[test]
    fn adjacent_ramps_keep_the_previous_end_before_the_next_control() {
        let mut doc = document();
        doc["instruments"]["part"] = json!({"source":{"vst3":{"plugin":"Synth"}}});
        doc["instruments"]["late"] = json!({"external":true});
        doc["instruments"]["early"] = json!({"external":true});
        doc["form"] = json!([
            {"section":"within","bars":1,"tonic":"C"},
            {"section":"before","bars":1,"tonic":"C"},
            {"section":"after","bars":1,"tonic":"C"}
        ]);
        doc["sections"] = json!({
            "within":{"events":[
                {"kind":"automation","instrument":"part","control":"pitch_bend","from_value":0,"to_value":1,"at":{"bar":1,"step":1},"duration_quarters":2},
                {"kind":"pitch_bend","instrument":"part","value":0.5,"at":{"bar":1,"step":9}},
                {"kind":"automation","instrument":"part","control":"cc:74","from_value":0,"to_value":127,"at":{"bar":1,"step":1},"duration_quarters":2},
                {"kind":"cc","instrument":"part","number":74,"value":64,"at":{"bar":1,"step":9}},
                {"kind":"mod_wheel","instrument":"late","value":0.5,"at":{"bar":1,"step":5}},
                {"kind":"mod_wheel","instrument":"early","value":0.5,"at":{"bar":1,"step":1}}
            ]},
            "before":{"events":[
                {"kind":"automation","instrument":"part","control":"pitch_bend","from_value":1,"to_value":0,"at":{"bar":1,"step":1},"duration_quarters":4},
                {"kind":"automation","instrument":"part","control":"cc:74","from_value":127,"to_value":0,"at":{"bar":1,"step":1},"duration_quarters":4}
            ]},
            "after":{"events":[
                {"kind":"automation","instrument":"part","control":"pitch_bend","from_value":0.25,"to_value":0,"at":{"bar":1,"step":1},"duration_quarters":4},
                {"kind":"automation","instrument":"part","control":"cc:74","from_value":64,"to_value":0,"at":{"bar":1,"step":1},"duration_quarters":4}
            ]}
        });
        let plan = compile(&yaml(&doc)).unwrap();
        let ppq = u64::from(plan.ticks_per_beat);
        let pitch_at = |tick: u64| {
            plan.lanes
                .iter()
                .filter(|lane| lane.id == "part")
                .flat_map(|lane| &lane.pattern.events)
                .filter_map(|event| match event {
                    MusicalEvent::PitchBend { tick: at, value } if *at == tick => Some(*value),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let cc_at = |tick: u64| {
            plan.performance_controls
                .iter()
                .filter_map(|control| match control.kind {
                    PerformanceControlKind::ControlChange { number: 74, value }
                        if control.tick == tick =>
                    {
                        Some(value)
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(
            plan.lanes
                .iter()
                .map(|lane| lane.id.as_str())
                .collect::<Vec<_>>(),
            ["part", "late", "early"]
        );
        assert_eq!(pitch_at(2 * ppq), [1.0, 0.5]);
        assert_eq!(cc_at(2 * ppq), [127, 64]);
        assert_eq!(pitch_at(8 * ppq), [0.0, 0.25]);
        assert_eq!(cc_at(8 * ppq), [0, 64]);

        let mut interior = doc.clone();
        interior["sections"]["within"]["events"]
            .as_array_mut()
            .unwrap()
            .push(json!({"kind":"cc","instrument":"part","number":74,"value":32,"at":{"bar":1,"step":5}}));
        let error = compile(&yaml(&interior)).unwrap_err();
        assert_eq!(
            error.message,
            "conflicting controls target the same instrument and parameter"
        );
        assert_eq!(error.path, "sections.within.events[6]");

        let mut overlapping = doc.clone();
        overlapping["sections"]["within"]["events"]
            .as_array_mut()
            .unwrap()
            .push(json!({"kind":"automation","instrument":"part","control":"cc:74","from_value":0,"to_value":1,"at":{"bar":1,"step":5},"duration_quarters":1}));
        let error = compile(&yaml(&overlapping)).unwrap_err();
        assert_eq!(error.path, "sections.within.events[6]");
        assert_eq!(
            error.message,
            "conflicting controls target the same instrument and parameter"
        );
    }

    fn part_automation_document(bars: usize, vst3: bool) -> Value {
        json!({
            "meta":{"title":"Automation","bpm":120,"meter":"4/4","tuning":"12edo","reference_octave":4,"gate":1},
            "form":[{"section":"a","bars":bars,"tonic":"C"}],
            "sections":{"a":{"parts":{"main":{"instrument":"lead","phrase":"rest"}}}},
            "phrases":{"rest":[".:16"]},
            "instruments":{"lead": if vst3 { json!({"source":{"vst3":{"plugin":"Synth"}}}) } else { json!({"external":true}) }}
        })
    }

    #[test]
    fn part_automation_matches_equivalent_events() {
        let cases = [
            (
                "repeats",
                1,
                None,
                false,
                json!({"pitch_bend":"0.2:4 0.4->0.6:4"}),
                json!([
                    {"kind":"pitch_bend","instrument":"lead","value":0.2,"at":{"bar":1,"step":1}},
                    {"kind":"automation","instrument":"lead","control":"pitch_bend","from_value":0.4,"to_value":0.6,"at":{"bar":1,"step":5},"duration_quarters":1},
                    {"kind":"pitch_bend","instrument":"lead","value":0.2,"at":{"bar":1,"step":9}},
                    {"kind":"automation","instrument":"lead","control":"pitch_bend","from_value":0.4,"to_value":0.6,"at":{"bar":1,"step":13},"duration_quarters":1}
                ]),
            ),
            (
                "at_bar",
                2,
                Some(2),
                false,
                json!({"pitch_bend":"0.1:4 -:12"}),
                json!([
                    {"kind":"pitch_bend","instrument":"lead","value":0.1,"at":{"bar":2,"step":1}}
                ]),
            ),
            (
                "tuplet",
                1,
                None,
                false,
                json!({"pitch_bend":"[0.2 0.3 0.4->0.6]:16"}),
                json!([
                    {"kind":"pitch_bend","instrument":"lead","value":0.2,"at":{"bar":1,"step":1}},
                    {"kind":"pitch_bend","instrument":"lead","value":0.3,"at":{"bar":1,"offset_quarters":"4/3"}},
                    {"kind":"automation","instrument":"lead","control":"pitch_bend","from_value":0.4,"to_value":0.6,"at":{"bar":1,"offset_quarters":"8/3"},"duration_quarters":"4/3"}
                ]),
            ),
            (
                "number",
                1,
                None,
                false,
                json!({"mod_wheel":0.5}),
                json!([
                    {"kind":"mod_wheel","instrument":"lead","value":0.5,"at":{"bar":1,"step":1}}
                ]),
            ),
            (
                "cc",
                1,
                None,
                true,
                json!({"cc:74":"0->127:4 -:12"}),
                json!([
                    {"kind":"automation","instrument":"lead","control":"cc:74","from_value":0,"to_value":127,"at":{"bar":1,"step":1},"duration_quarters":1}
                ]),
            ),
            (
                "parameter",
                1,
                None,
                false,
                json!({"macro.mouth":"0.2->0.6:4 -:12"}),
                json!([
                    {"kind":"automation","instrument":"lead","parameter":"macro.mouth","from_value":0.2,"to_value":0.6,"at":{"bar":1,"step":1},"duration_quarters":1}
                ]),
            ),
        ];
        let shape = |doc: &Value| {
            let plan = compile(&yaml(doc)).unwrap();
            let events = plan
                .lanes
                .iter()
                .find(|lane| lane.id == "lead")
                .map(|lane| serde_json::to_value(&lane.pattern.events).unwrap())
                .unwrap_or_else(|| json!([]));
            let controls = plan
                .performance_controls
                .iter()
                .map(|control| match control.kind {
                    PerformanceControlKind::ControlChange { number, value } => {
                        format!("{}:{number}:{value}", control.tick)
                    }
                    PerformanceControlKind::KeySwitch { note, mode, down } => {
                        format!("{}:key:{note}:{mode:?}:{down}", control.tick)
                    }
                })
                .collect::<Vec<_>>();
            (events, controls)
        };
        for (name, bars, at_bar, vst3, automation, events) in cases {
            let mut part_doc = part_automation_document(bars, vst3);
            part_doc["sections"]["a"]["parts"]["main"]["automation"] = automation;
            if let Some(bar) = at_bar {
                part_doc["sections"]["a"]["parts"]["main"]["at_bar"] = json!(bar);
            }
            let mut events_doc = part_automation_document(bars, vst3);
            events_doc["sections"]["a"]["events"] = events;
            if let Some(bar) = at_bar {
                events_doc["sections"]["a"]["parts"]["main"]["at_bar"] = json!(bar);
            }
            assert_eq!(shape(&part_doc), shape(&events_doc), "{name}");
        }
    }

    #[test]
    fn part_automation_swing_matches_note_starts() {
        let mut doc = part_automation_document(1, false);
        doc["meta"]["swing"] = json!({"subdivision":8,"ratio":"2/3"});
        doc["phrases"]["rest"] = json!([".:2 1:2 .:12"]);
        doc["sections"]["a"]["parts"]["main"]["automation"] = json!({"mod_wheel":"-:2 0.5:2 -:12"});
        let plan = compile(&yaml(&doc)).unwrap();
        let note_tick = plan.lanes[0]
            .pattern
            .events
            .iter()
            .find_map(|event| match event {
                MusicalEvent::Note { tick, .. } => Some(*tick),
                _ => None,
            })
            .expect("note");
        let automation_tick = plan.lanes[0]
            .pattern
            .events
            .iter()
            .find_map(|event| match event {
                MusicalEvent::ModWheel { tick, .. } => Some(*tick),
                _ => None,
            })
            .expect("mod wheel");
        assert_eq!(automation_tick, note_tick);
        assert_eq!(note_tick, 2 * u64::from(plan.ticks_per_beat) / 3);
    }

    #[test]
    fn part_automation_errors_identify_the_token() {
        let template = "meta: {title: Automation, bpm: 120, meter: 4/4}\nform: [{section: a, bars: 1, tonic: C}]\nsections:\n  a:\n    parts:\n      main:\n        instrument: lead\n        phrase: rest\n        automation:\n          pitch_bend: '{pattern}'\nphrases:\n  rest: ['.:16']\ninstruments:\n  lead: {external: true}\n";
        let length = compile(&template.replace("{pattern}", "0.5:3")).unwrap_err();
        assert_eq!(length.path, "sections.a.parts.main.automation.pitch_bend");
        for (pattern, message, actual) in [
            (
                ".:16",
                "use - to hold an automation value instead of .",
                ".",
            ),
            (
                "1.5:16",
                "control value is outside its allowed range",
                "1.5",
            ),
        ] {
            let text = template.replace("{pattern}", pattern);
            let error = compile(&text).unwrap_err();
            assert_eq!(error.path, "sections.a.parts.main.automation.pitch_bend");
            assert_eq!(error.message, message);
            assert_eq!(error.detail["actual"], actual);
            assert_eq!(error.detail["line"], 10);
            assert_eq!(error.detail["column"], 24);
        }
    }

    #[test]
    fn instrument_swing_and_offsets_apply_after_notated_expressions() {
        let mut doc = expression_document();
        doc["meta"]["swing"] = json!({"subdivision":8,"ratio":"2/3"});
        doc["form"][0]["swing"] = json!({"subdivision":8,"ratio":"3/4"});
        doc["instruments"]["lead"]["swing"] = json!({"subdivision":8,"ratio":"1/2"});
        doc["instruments"]["lead"]["gate"] = json!(1);
        doc["instruments"]["lead"]["timing_offset_steps"] = json!("1/2");
        doc["phrases"]["line"] = json!(["1:2 3:14"]);
        assert_eq!(
            notes(&compile(&doc.to_string()).unwrap(), "lead"),
            [(q(1, 8), q(1, 2), 60, 100), (q(5, 8), q(27, 8), 64, 100)]
        );
        doc["instruments"]["lead"]["timing_offset_steps"] = json!("-1/2");
        let error = compile(&doc.to_string()).unwrap_err();
        assert_eq!(error.path, "phrases.line[0]");
        assert_eq!(error.message, "timing offset places event outside score");
    }

    #[test]
    fn drum_phrases_repeat_and_bar_lists_select_overrides() {
        let mut doc = expression_document();
        doc["form"][0]["bars"] = json!(4);
        doc["sections"]["a"] = json!({"drums":"beat"});
        doc["instruments"]["drum"] = json!({"external":true,"trigger_note_midi":36});
        doc["drums"] = json!({"beat":{"drum":"x... .... .... .... || .... x... .... ....","overrides":[{"when":{"bars":[3,"last"]},"drum":".... .... X... ...."}]}});
        assert_eq!(
            notes(&compile(&doc.to_string()).unwrap(), "drum")
                .iter()
                .map(|n| (n.0.clone(), n.3))
                .collect::<Vec<_>>(),
            [
                (q(0, 1), 100),
                (q(5, 1), 100),
                (q(10, 1), 120),
                (q(14, 1), 120)
            ]
        );
        doc["form"][0]["bars"] = json!(3);
        let error = compile(&doc.to_string()).unwrap_err();
        assert_eq!(error.path, "drums.beat.drum");
        assert_eq!(
            error.message,
            "a 2-bar drum pattern cannot repeat evenly over 3 bars"
        );
    }

    #[test]
    fn drum_notes_point_at_their_token_and_fit_a_short_last_bar() {
        let score = "\
meta: {title: Drums, bpm: 120, meter: 4/4, gate: 1}
form:
  - {section: a, bars: 2, tonic: C, last_bar_quarters: 2}
sections:
  a: {drums: beat}
drums:
  beat:
    items:
      - kick: 'x... .... | .... x... || x... ...X'
instruments:
  kick: {external: true, trigger_note_midi: 36}
";
        let plan = compile(score).unwrap();
        assert_eq!(
            plan.lanes[0]
                .sources
                .iter()
                .map(|source| (source.bar, source.step.as_str(), source.line, source.column))
                .collect::<Vec<_>>(),
            [
                (1, "1", 9, 16),
                (1, "13", 9, 33),
                (2, "1", 9, 41),
                (2, "8", 9, 49)
            ]
        );
        assert_eq!(plan.lanes[0].sources[3].path, "drums.beat.items[0].kick");

        let error = compile(
            &score
                .replace("...X'", "....'")
                .replace("|| x...", "|| x..z"),
        )
        .unwrap_err();
        assert_eq!((error.line, error.column), (9, 44));
        let error = compile(&score.replace("...X'", "... .... ....'")).unwrap_err();
        assert_eq!((error.line, error.column), (9, 41));

        let folded = score.replace(
            "  a: {drums: beat}\n",
            "  a:\n    drums: beat\n    chords:\n    - >-\n      1:maj ||\n      4:maj:8\n      5:7:8\n",
        );
        let error = compile(&folded).unwrap_err();
        assert_eq!((error.line, error.column), (10, 7));
        assert_eq!(error.detail["actual"], "4:maj:8 5:7:8");
    }

    #[test]
    fn anticipated_harmony_guides_bass_references() {
        let mut doc = expression_document();
        doc["form"][0]["bars"] = json!(2);
        doc["sections"]["a"] = json!({"chords":["1:maj","<4:maj"],"parts":{"main":{"instrument":"lead","phrase":"line","register":"bass"}}});
        doc["instruments"]["lead"]["gate"] = json!(1);
        doc["phrases"]["line"] = json!({"relative_to":"chord_bass","items":[".:15 1:17"]});
        let plan = compile(&doc.to_string()).unwrap();
        assert_eq!(notes(&plan, "lead"), [(q(15, 4), q(17, 4), 29, 100)]);
        assert_eq!(
            plan.sections[0].chords[1].tick,
            15 * u64::from(plan.ticks_per_beat) / 4
        );
        let mut crossing = document();
        crossing["form"] = json!([{"section":"before","bars":1,"tonic":"C"},{"section":"after","bars":1,"tonic":"C"}]);
        crossing["sections"] = json!({"before":{"chords":["1:maj"]},"after":{"chords":["<4:maj"],"parts":{"main":{"instrument":"part","phrase":"line","register":"bass"}}}});
        crossing["phrases"]["line"] = json!({"relative_to":"chord_bass","items":["1:16"]});
        let crossing = compile(&yaml(&crossing)).unwrap();
        assert_eq!(
            crossing.sections[1].chords[0].tick,
            15 * u64::from(crossing.ticks_per_beat) / 4
        );
        assert_eq!(notes(&crossing, "part"), [(q(4, 1), q(4, 1), 29, 100)]);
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
        doc["time_changes"] = json!([{"at":{"bar":1,"step":5},"bpm":60,"over_quarters":1},{"at":{"bar":1,"step":9},"bpm":120,"over_quarters":"1/2"}]);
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
            .push(json!({"at":{"bar":1,"offset_quarters":"3/2"},"bpm":100}));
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
            "sections.phrase.events[1]"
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
            {"kind": "mod_wheel", "instrument": "part", "value": 0.5, "at": {"bar": 1, "step": 1}}
        ]);
        let plan = compile(&yaml(&doc)).unwrap();
        assert!(plan.lanes.iter().any(|lane| {
            lane.pattern
                .events
                .iter()
                .any(|event| matches!(event, MusicalEvent::ModWheel { value, .. } if *value == 0.5))
        }));
        doc["sections"]["phrase"]["events"] = json!([
            {"kind": "parameter_change", "instrument": "part", "parameter": "cutoff", "native_value": 0.5, "at": {"bar": 1, "step": 1}}
        ]);
        let error = compile(&yaml(&doc)).unwrap_err();
        assert_eq!(error.path, "sections.phrase.events[0].instrument");
        assert!(error.message.contains("built-in"));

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
            json!({"parts":{"main":{"instrument":"part","phrase":"phrase"}}});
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
        doc["sections"]["phrase"]["parts"]["main"]["instrument"] = json!("kick");
        assert!(
            compile(&yaml(&doc))
                .unwrap_err()
                .message
                .contains("only support trigger notes")
        );
        doc["sections"]["phrase"]["parts"]["main"]["instrument"] = json!("part");
        for event in [
            json!({"kind":"mod_wheel", "instrument":"kick", "value":0, "at":{"bar":1,"step":1}}),
            json!({"kind":"sustain", "instrument":"kick", "down":true, "at":{"bar":1,"step":1}}),
        ] {
            doc["sections"]["phrase"]["events"] = json!([event]);
            let error = compile(&yaml(&doc)).unwrap_err();
            assert_eq!(error.path, "sections.phrase.events[0].instrument");
            assert!(error.message.contains("kit id"));
        }
        doc["sections"]["phrase"]["events"] =
            json!([{"kind":"sustain", "instrument":"drums", "down":true, "at":{"bar":1,"step":1}}]);
        let plan = compile(&yaml(&doc)).unwrap();
        assert!(plan.lanes.iter().any(|lane| {
            lane.id == "drums"
                && lane
                    .pattern
                    .events
                    .iter()
                    .any(|event| matches!(event, MusicalEvent::SustainPedal { down: true, .. }))
        }));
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
            "sections.verse.parts.main.lyrics"
        );
        document["sections"]["verse"]["parts"]["main"]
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
        doc["sections"]["phrase"]["parts"]["main"]["instrument"] = json!("take");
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
            "automation":{"tracks":{"part":{"source:Cutoff":{"phrase":"1+1/7=0.5"}}}}
        });
        let plan = compile(&yaml(&doc)).unwrap();
        let mix = plan.mix.as_ref().unwrap();
        assert_eq!(mix.tracks.len(), 2);
        assert_eq!(mix.buses.len(), 2);
        assert_eq!(mix.sidechain.len(), 1);
        assert_eq!(
            plan.automation[0].points[0].tick * 7,
            u64::from(plan.ticks_per_beat)
        );

        // Names that are also numeric fields stay ordinary IDs.
        let mut gated = doc.clone();
        let phrase = gated["sections"]["phrase"].take();
        gated["sections"] = json!({"gate": phrase});
        gated["form"][0]["section"] = json!("gate");
        gated["mix"]["buses"] = json!({"rhythm":{"kind":"group"},"gate":{"kind":"return"}});
        gated["mix"]["tracks"]["part"]["sends"] = json!({"gate":-12});
        gated["mix"]["automation"] = json!({"tracks":{"part":{"volume":{"gate":-3}}}});
        gated["instruments"]["part"]["source"]["vst3"]["params"] = json!({"gate":0.5});
        let gated = compile(&yaml(&gated)).unwrap();
        assert!(gated.mix.unwrap().tracks["part"].sends.contains_key("gate"));
        assert!(matches!(
            gated.automation[0].points[0].value,
            production::ParameterValue::Number(-3.0)
        ));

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
    }

    #[test]
    fn ducking_dips_the_track_gain_at_each_trigger_note() {
        let mut doc = document();
        doc["instruments"]["part"]["gain_db"] = json!(-3);
        doc["instruments"]["kick"] = json!({"kit":"drums", "trigger_note_midi":36});
        doc["kits"] = json!({"drums":{"source":{"vst3":{"plugin":"drum-kit"}}}});
        doc["drums"] = json!({"beat":{"kick":"x...x..........."}});
        doc["sections"]["phrase"]["drums"] = json!("beat");
        doc["mix"] = json!({"ducking":[
            {"from":"kick", "to":"part", "depth_db":-6, "release_quarters":"1/2"}
        ]});
        let points = |doc: &serde_json::Value| {
            let plan = compile(&yaml(doc)).unwrap();
            plan.automation[0]
                .points
                .iter()
                .map(|point| {
                    let production::ParameterValue::Number(value) = point.value else {
                        panic!("ducking writes dB values");
                    };
                    (point.tick, value)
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

        doc["mix"]["automation"] = json!({"tracks":{"part":{"volume":{"phrase":-1}}}});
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
    fn unknown_field_and_event_kind_are_errors() {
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
        verse["parts"]["main"]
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

    #[test]
    fn inline_chords_deduplicate_and_carry_tone_velocities() {
        let mut doc = document();
        doc["form"][0]["bars"] = json!(2);
        doc["sections"]["phrase"]["parts"]["main"] = json!({
            "instrument": "part",
            "phrase": ["(#1 b2 5)^:4 .:12 | (3 5)^@80:2 - - .:12"]
        });
        let plan = compile(&doc.to_string()).unwrap();
        assert_eq!(
            notes(&plan, "part"),
            [
                (q(0, 1), q(1, 1), 61, 116),
                (q(0, 1), q(1, 1), 67, 116),
                (q(4, 1), q(1, 1), 64, 96),
                (q(4, 1), q(1, 1), 67, 96)
            ],
            "#1 and b2 resolve to the same MIDI note and merge; the tie extends the chord"
        );
    }

    #[test]
    fn pedal_repedals_releases_at_part_end_and_rejects_conflicts() {
        fn pedals(plan: &ScorePlan) -> Vec<(Quarter, bool)> {
            plan.lanes[0]
                .pattern
                .events
                .iter()
                .filter_map(|event| match event {
                    MusicalEvent::SustainPedal { tick, down } => Some((
                        q(
                            i64::try_from(*tick).unwrap(),
                            i64::from(plan.ticks_per_beat),
                        ),
                        *down,
                    )),
                    _ => None,
                })
                .collect()
        }

        let mut doc = document();
        doc["sections"]["phrase"]["parts"]["main"]["pedal"] = json!(["p---p---p---p---"]);
        let plan = compile(&doc.to_string()).unwrap();
        assert_eq!(
            pedals(&plan),
            [
                (q(0, 1), true),
                (q(31, 32), false),
                (q(1, 1), true),
                (q(63, 32), false),
                (q(2, 1), true),
                (q(95, 32), false),
                (q(3, 1), true),
                (q(127, 32), false)
            ]
        );

        doc["form"]
            .as_array_mut()
            .unwrap()
            .push(json!({"section":"phrase","bars":1,"tonic":"C","scale":"ionian"}));
        let plan = compile(&doc.to_string()).unwrap();
        assert_eq!(
            pedals(&plan),
            [
                (q(0, 1), true),
                (q(31, 32), false),
                (q(1, 1), true),
                (q(63, 32), false),
                (q(2, 1), true),
                (q(95, 32), false),
                (q(3, 1), true),
                (q(127, 32), false),
                (q(4, 1), true),
                (q(159, 32), false),
                (q(5, 1), true),
                (q(191, 32), false),
                (q(6, 1), true),
                (q(223, 32), false),
                (q(7, 1), true),
                (q(255, 32), false)
            ],
            "consecutive occurrences release before the next press instead of colliding at the boundary"
        );
        doc["form"].as_array_mut().unwrap().pop();

        doc["form"][0]["bars"] = json!(6);
        doc["sections"]["phrase"]["parts"]["main"]["loop"] = json!(true);
        doc["sections"]["phrase"]["parts"]["main"]["pedal"] =
            json!(["p--------------- || ---------------.", "................"]);
        assert_eq!(
            pedals(&compile(&doc.to_string()).unwrap()),
            [
                (q(0, 1), true),
                (q(31, 4), false),
                (q(12, 1), true),
                (q(79, 4), false)
            ],
            "the three bars of the list repeat over the part"
        );
        doc["form"][0]["bars"] = json!(4);
        let error = compile(&doc.to_string()).unwrap_err();
        assert_eq!(error.path, "sections.phrase.parts.main.pedal");
        doc["form"][0]["bars"] = json!(1);

        doc["sections"]["phrase"]["parts"]["main"]["pedal"] = json!(["-p-- ---- ---- ----"]);
        let error = compile(&doc.to_string()).unwrap_err();
        assert!(error.message.contains("without a preceding pedal press"));

        doc["sections"]["phrase"]["parts"]["main"]["pedal"] = json!(["p---------------"]);
        doc["sections"]["phrase"]["parts"]["second"] = json!({
            "instrument": "part", "phrase": "phrase", "pedal": "p---------------"
        });
        let error = compile(&doc.to_string()).unwrap_err();
        assert!(error.message.contains("multiple parts with pedal"));
    }

    #[test]
    fn events_cover_hit_arrays_phrase_slices_and_unified_controls() {
        let mut doc = document();
        doc["instruments"]["part"]["trigger_note_midi"] = json!(36);
        doc["instruments"]["other"] = json!({"external":true,"trigger_note_midi":38});
        doc["instruments"]["keys"] = json!({"source":{"vst3":{"plugin":"Synth"}}});
        doc["phrases"]["line"] = json!(["1:4 3:4 5:4 7:4"]);
        doc["sections"]["phrase"]
            .as_object_mut()
            .unwrap()
            .remove("parts");
        doc["sections"]["phrase"]["events"] = json!([
            {"kind":"hit","instrument":["part","other"],"velocity":90,"at":{"bar":1,"step":1}},
            {"kind":"phrase","instrument":"part","phrase":"line","slice_steps":{"start":5,"count":4},"at":{"bar":1,"step":9}},
            {"kind":"sustain","instrument":"keys","down":true,"at":{"bar":1,"step":1}},
        ]);
        let plan = compile(&yaml(&doc)).unwrap();
        assert_eq!(
            notes(&plan, "part"),
            [(q(0, 1), q(1, 4), 36, 90), (q(2, 1), q(1, 1), 64, 100)]
        );
        assert_eq!(notes(&plan, "other"), [(q(0, 1), q(1, 4), 38, 90)]);
        assert!(plan.lanes.iter().any(|lane| {
            lane.id == "keys"
                && lane
                    .pattern
                    .events
                    .iter()
                    .any(|event| matches!(event, MusicalEvent::SustainPedal { down: true, .. }))
        }));

        doc["sections"]["phrase"]["events"] = json!([
            {"kind":"articulation","instrument":"part","name":"mute","at":{"bar":1,"step":1},"duration_quarters":1}
        ]);
        let error = compile(&yaml(&doc)).unwrap_err();
        assert!(error.message.contains("VST3 source or kit"));

        doc["sections"]["phrase"]["events"] = json!([
            {"kind":"parameter_change","instrument":"keys","parameter":"cutoff","native_value":0.5,"at":{"bar":1,"step":1}}
        ]);
        let error = compile(&yaml(&doc)).unwrap_err();
        assert!(error.message.contains("built-in"));
    }

    #[test]
    fn time_changes_use_musical_coordinates() {
        let mut doc = document();
        doc["form"] = json!([
            {"section":"phrase","bars":1,"tonic":"C"},
            {"section":"phrase","bars":1,"tonic":"C"}
        ]);
        let tempos = |doc: &Value| {
            let plan = compile(&yaml(doc)).unwrap();
            plan.timeline
                .tempo_changes
                .iter()
                .map(|change| {
                    (
                        q(
                            i64::try_from(change.tick).unwrap(),
                            i64::from(plan.ticks_per_beat),
                        ),
                        change.bpm,
                    )
                })
                .collect::<Vec<_>>()
        };
        doc["time_changes"] =
            json!([{"at":{"section":"phrase","occurrence":2,"bar":1,"step":9},"bpm":60}]);
        assert_eq!(tempos(&doc), [(q(0, 1), 120.0), (q(6, 1), 60.0)]);
        doc["time_changes"] = json!([{"at":{"bar":2,"step":9},"bpm":60}]);
        assert_eq!(tempos(&doc), [(q(0, 1), 120.0), (q(6, 1), 60.0)]);
        doc["time_changes"] = json!([{"at":{"bar":3,"step":1},"bpm":60}]);
        assert!(compile(&yaml(&doc)).is_err(), "bar past the score end");
        doc["time_changes"] = json!([
            {"at":{"section":"phrase","occurrence":2,"bar":1,"step":9},"bpm":60},
            {"at":{"bar":2,"step":9},"bpm":90}
        ]);
        assert!(compile(&yaml(&doc)).is_err(), "duplicate tempo position");
    }

    #[test]
    fn chords_bars_lower_equal_explicit_and_anticipated_changes() {
        let mut doc = document();
        doc["form"][0]["bars"] = json!(2);
        doc["sections"]["phrase"]
            .as_object_mut()
            .unwrap()
            .remove("parts");
        doc["sections"]["phrase"]["chords"] = json!("1:maj:8 4:maj:8 || <5:maj");
        let plan = compile(&doc.to_string()).unwrap();
        let ppq = u64::from(plan.ticks_per_beat);
        assert_eq!(
            plan.sections[0]
                .chords
                .iter()
                .map(|change| (change.tick, change.chord.clone()))
                .collect::<Vec<_>>(),
            [
                (0, "1:maj".to_owned()),
                (2 * ppq, "4:maj".to_owned()),
                (15 * ppq / 4, "5:maj".to_owned())
            ]
        );
        for (chords, path, actual) in [
            (
                json!(["1:maj || 1:maj:8 4:maj:4"]),
                "sections.phrase.chords[0]",
                json!("1:maj:8 4:maj:4"),
            ),
            (
                json!(["1:maj", "1:maj 4:what"]),
                "sections.phrase.chords[1]",
                json!("4:what"),
            ),
            (
                json!(["1:maj || 4:maj", "5:maj"]),
                "sections.phrase.chords",
                Value::Null,
            ),
        ] {
            doc["sections"]["phrase"]["chords"] = chords;
            let error = compile(&doc.to_string()).unwrap_err();
            assert_eq!(error.path, path);
            assert_eq!(error.detail["actual"], actual);
        }
    }

    #[test]
    fn register_and_octave_resolve_from_part_then_instrument() {
        let mut doc = document();
        doc["phrases"]["phrase"] = json!(["1:16"]);
        doc["instruments"]["part"]["register"] = json!("bass");
        let pitches = |doc: &Value| {
            notes(&compile(&yaml(doc)).unwrap(), "part")
                .into_iter()
                .map(|note| note.2)
                .collect::<Vec<_>>()
        };
        assert_eq!(pitches(&doc), [36], "instrument register bass");
        doc["sections"]["phrase"]["parts"]["main"]["register"] = json!("standard");
        doc["sections"]["phrase"]["parts"]["main"]["octave"] = json!(5);
        assert_eq!(pitches(&doc), [72], "part register and octave win");
        doc["sections"]["phrase"]["parts"]["main"]
            .as_object_mut()
            .unwrap()
            .remove("register");
        doc["sections"]["phrase"]["parts"]["main"]
            .as_object_mut()
            .unwrap()
            .remove("octave");
        doc["instruments"]["part"]
            .as_object_mut()
            .unwrap()
            .remove("register");
        doc["instruments"]["part"]["octave"] = json!(3);
        assert_eq!(pitches(&doc), [48], "instrument octave is the fallback");
    }
}
