//! Score performance content: notes, drums, control events, harmony.

use super::{
    Export, ExportError, ExportFile, ExportTrack, SongSection, TrackRole, add_file, clips_for,
    file_identifier, fraction, instrument_of, omit, rational, to_quarters,
};
use crate::score::syntax;
use num_rational::BigRational;
use riffra_api::output::ScoreExportOmission;
use riffra_catalog::instrument::BuiltInInstrumentCatalog;
use riffra_core::{
    AudioClip, CreativeSession, FadeShape, HarmonyEvent, InstrumentControlEventKind,
    InternalInstrumentResource, KeySwitchMode, TrackId, TrackInstrumentSource,
};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::path::{Path, PathBuf};

/// Chromatic spellings used for notes outside the section scale.
const CHROMATIC: &[&str] = &[
    "1", "b2", "2", "b3", "3", "4", "#4", "5", "b6", "6", "b7", "7",
];

/// Chord qualities recognized when a harmony event has no Score spelling.
const QUALITIES: &[(&str, &[i32])] = &[
    ("maj", &[0, 4, 7]),
    ("m", &[0, 3, 7]),
    ("dim", &[0, 3, 6]),
    ("aug", &[0, 4, 8]),
    ("sus2", &[0, 2, 7]),
    ("sus4", &[0, 5, 7]),
    ("maj7", &[0, 4, 7, 11]),
    ("7", &[0, 4, 7, 10]),
    ("m7", &[0, 3, 7, 10]),
    ("m7b5", &[0, 3, 6, 10]),
    ("dim7", &[0, 3, 6, 9]),
    ("mMaj7", &[0, 3, 7, 11]),
    ("6", &[0, 4, 7, 9]),
    ("m6", &[0, 3, 7, 9]),
    ("maj9", &[0, 2, 4, 7, 11]),
    ("9", &[0, 2, 4, 7, 10]),
    ("m9", &[0, 2, 3, 7, 10]),
    ("add9", &[0, 2, 4, 7]),
    ("7sus4", &[0, 5, 7, 10]),
    ("11", &[0, 2, 4, 5, 7, 10]),
    ("13", &[0, 2, 4, 5, 7, 9, 10]),
];

/// One performance part in a section.
#[derive(PartialEq)]
struct Part {
    instrument: String,
    part: String,
    material: Vec<String>,
}

/// One section's rendered body.
#[derive(Default, PartialEq)]
struct Content {
    velocity: Option<u8>,
    parts: Vec<Part>,
    /// Pedal bars, shortened to their repeating unit, by part name.
    pedals: Vec<(String, Vec<String>)>,
    /// Part automation declarations by part name.
    automations: BTreeMap<String, Map<String, Value>>,
    /// Phrases for notes crossing the section end: name, then bar items.
    crossings: Vec<(String, Vec<String>)>,
    events: Vec<Value>,
    chords: Option<Vec<String>>,
    /// Every bar of the section by kit member ID.
    drums: BTreeMap<String, Vec<String>>,
    /// Base velocity of the drum grids, when it differs from the default.
    drum_velocity: Option<u8>,
    /// Kit hits when a section cannot use drum grids.
    hits: Vec<Value>,
    /// Audio clips in canonical order, without their Score IDs.
    audio: Vec<AudioDeclaration>,
    notes: Option<String>,
    tonic: String,
    scale: Option<String>,
}

/// One note on the absolute timeline.
#[derive(Clone, Copy, Debug)]
struct Note {
    start: u64,
    end: u64,
    midi: u8,
    velocity: u8,
}

/// Simultaneous notes of one onset and duration: one phrase token.
#[derive(Clone, Debug)]
struct ChordEvent {
    start: u64,
    end: u64,
    notes: Vec<Note>,
}

/// One drum hit on the absolute timeline.
#[derive(Clone)]
struct Hit {
    part: String,
    start: u64,
    length: u64,
    velocity: u8,
}

/// One audio clip of a section before its Score ID is assigned.
#[derive(PartialEq)]
struct AudioDeclaration {
    name: String,
    body: Value,
}

/// One articulation interval on the absolute timeline.
struct Articulation {
    instrument: String,
    name: String,
    start: u64,
    end: u64,
    /// Source order of the key switch that opens the interval.
    order: u32,
}

/// Renders every section body and writes the performance documents.
///
/// # Errors
/// Returns an error when a section cannot be expressed.
pub(super) fn apply(
    export: &mut Export<'_>,
    document: &mut Map<String, Value>,
) -> Result<(), ExportError> {
    report_clips(export);
    let performance = performance(export)?;
    let articulations = articulations(export);
    for articulation in &articulations {
        export
            .written_articulations
            .entry(articulation.instrument.clone())
            .or_default()
            .insert(articulation.name.clone());
    }
    let mut contents: Vec<Content> = Vec::new();
    let mut names = Vec::new();
    let mut used = BTreeSet::new();
    let mut bodies = Vec::with_capacity(export.sections.len());
    for index in 0..export.sections.len() {
        let section = export.sections[index].clone();
        let content = build(export, &section, &performance, &articulations)?;
        let body = contents.iter().position(|other| other == &content);
        bodies.push(match body {
            Some(body) => body,
            None => {
                names.push(super::unique_id(
                    &export.sections[index].base,
                    "section",
                    &mut used,
                ));
                contents.push(content);
                contents.len() - 1
            }
        });
    }
    // A phrase material used in more than one place is hoisted to the
    // top-level `phrases` dictionary; single-use material stays inline in
    // its part. Crossing phrases are always top-level because `phrase`
    // events reference them by name.
    let mut uses = BTreeMap::<Vec<String>, usize>::new();
    for content in &contents {
        for part in &content.parts {
            *uses.entry(part.material.clone()).or_default() += 1;
        }
    }
    let mut phrases = Map::new();
    let mut used_phrase_names = BTreeSet::new();
    for content in &contents {
        for (name, material) in &content.crossings {
            used_phrase_names.insert(name.clone());
            phrases.insert(
                name.clone(),
                Value::Array(
                    material
                        .iter()
                        .map(|bar| Value::String(bar.clone()))
                        .collect(),
                ),
            );
        }
    }
    let mut hoisted = BTreeMap::<Vec<String>, String>::new();
    for (body, content) in contents.iter().enumerate() {
        for part in &content.parts {
            if uses[&part.material] > 1 && !hoisted.contains_key(&part.material) {
                let name = super::unique_id(
                    &format!("{}_{}", names[body], part.part),
                    "phrase",
                    &mut used_phrase_names,
                );
                phrases.insert(
                    name.clone(),
                    Value::Array(
                        part.material
                            .iter()
                            .map(|bar| Value::String(bar.clone()))
                            .collect(),
                    ),
                );
                hoisted.insert(part.material.clone(), name);
            }
        }
    }
    let mut drums = Map::new();
    let mut sections = Map::new();
    let mut clip_ids = BTreeSet::new();
    for (body, content) in contents.into_iter().enumerate() {
        let name = &names[body];
        let mut section = Map::new();
        if let Some(parts) = parts(&content, &hoisted) {
            section.insert("parts".into(), parts);
        }
        if !content.drums.is_empty() {
            let mut definition = Map::new();
            if let Some(velocity) = content.drum_velocity {
                definition.insert("velocity".into(), json!(velocity));
            }
            definition.append(&mut drum_definition(&content.drums));
            drums.insert(format!("{name}_drums"), Value::Object(definition));
            section.insert("drums".into(), Value::String(format!("{name}_drums")));
        }
        if !content.events.is_empty() {
            section.insert("events".into(), Value::Array(content.events));
        }
        if let Some(chords) = content.chords {
            section.insert("chords".into(), bar_pattern(&chords));
        }
        if !content.audio.is_empty() {
            section.insert(
                "audio_clips".into(),
                Value::Array(
                    content
                        .audio
                        .into_iter()
                        .map(|clip| {
                            let AudioDeclaration {
                                name: clip_name,
                                mut body,
                            } = clip;
                            body["id"] = json!(super::unique_id(&clip_name, "clip", &mut clip_ids));
                            body
                        })
                        .collect(),
                ),
            );
        }
        if let Some(velocity) = content.velocity {
            section.insert("velocity".into(), json!(velocity));
        }
        if let Some(notes) = content.notes {
            section.insert("notes".into(), Value::String(notes));
        }
        sections.insert(name.clone(), Value::Object(section));
    }
    for (index, section) in export.sections.iter_mut().enumerate() {
        section.name.clone_from(&names[bodies[index]]);
    }
    if !phrases.is_empty() {
        document.insert("phrases".into(), Value::Object(phrases));
    }
    if !drums.is_empty() {
        document.insert("drums".into(), Value::Object(drums));
    }
    document.insert("sections".into(), Value::Object(sections));
    Ok(())
}

/// Reports the MIDI clips the Score cannot carry.
fn report_clips(export: &mut Export<'_>) {
    let session = export.session;
    let tracks = &export.tracks;
    let omissions = &mut export.omissions;
    for track in tracks {
        for clip in session
            .arrangement
            .midi_clips
            .iter()
            .filter(|clip| clip.track_id == track.track.id)
        {
            let subject = format!("track \"{}\" / clip \"{}\"", track.track.name, clip.name);
            if clip.muted {
                omit(omissions, subject.clone(), "the clip is muted");
                continue;
            }
            if clip.loop_enabled {
                omit(omissions, subject.clone(), "the clip loops");
            }
            if clip.notes.iter().any(|note| note.lyric.is_some()) {
                omit(
                    omissions,
                    subject.clone(),
                    "the Score cannot store note lyrics",
                );
            }
            for note in &clip.notes {
                if note.channel != 1 {
                    omit(
                        omissions,
                        format!(
                            "{} / note {} at tick {}",
                            subject,
                            note.note,
                            clip.start_tick.0.saturating_add(note.start_tick.0)
                        ),
                        format!(
                            "the Score cannot store MIDI channel {}; the note is written on channel 1",
                            note.channel
                        ),
                    );
                }
            }
        }
    }
}

fn parts(content: &Content, hoisted: &BTreeMap<Vec<String>, String>) -> Option<Value> {
    let mut result = Map::new();
    for part in &content.parts {
        let mut declaration = json!({"instrument": part.instrument});
        declaration["phrase"] = match hoisted.get(&part.material) {
            Some(name) => Value::String(name.clone()),
            None => Value::Array(
                part.material
                    .iter()
                    .map(|bar| Value::String(bar.clone()))
                    .collect(),
            ),
        };
        if let Some((_, bars)) = content.pedals.iter().find(|(name, _)| name == &part.part) {
            declaration["pedal"] = bar_pattern(bars);
        }
        if let Some(automation) = content.automations.get(&part.part) {
            declaration["automation"] = Value::Object(automation.clone());
        }
        result.insert(part.part.clone(), declaration);
    }
    (!result.is_empty()).then_some(Value::Object(result))
}

/// Writes bars as one pattern string, or as a list of four-bar strings.
fn bar_pattern(bars: &[String]) -> Value {
    if bars.len() <= 4 {
        return json!(bars.join(" || "));
    }
    bars.chunks(4)
        .map(|bars| json!(bars.join(" || ")))
        .collect()
}

/// Writes the drum bars of one section as a definition: instruments alone when
/// one or two bars repeat, and items of two bars otherwise.
fn drum_definition(lanes: &BTreeMap<String, Vec<String>>) -> Map<String, Value> {
    let count = lanes.values().next().map_or(0, Vec::len);
    let period = period(count, |left, right| {
        lanes.values().all(|bars| bars[left] == bars[right])
    });
    if period <= 2 {
        return drum_lanes(lanes, 0..period);
    }
    let mut items = Vec::<(Map<String, Value>, usize)>::new();
    for start in (0..period).step_by(2) {
        let (bars, times) = if start + 1 == period {
            (start..start + 1, 1)
        } else if lanes.values().all(|bars| bars[start] == bars[start + 1]) {
            (start..start + 1, 2)
        } else {
            (start..start + 2, 1)
        };
        let item = drum_lanes(lanes, bars);
        match items.last_mut() {
            Some((previous, repeated)) if *previous == item => *repeated += times,
            _ => items.push((item, times)),
        }
    }
    let items = items
        .into_iter()
        .map(|(mut item, times)| {
            if times > 1 {
                item.insert("times".into(), json!(times));
            }
            Value::Object(item)
        })
        .collect();
    Map::from_iter([("items".into(), Value::Array(items))])
}

/// Writes the instruments that sound in a range of bars, or one silent
/// instrument that keeps its length.
fn drum_lanes(lanes: &BTreeMap<String, Vec<String>>, bars: Range<usize>) -> Map<String, Value> {
    let sounds = |lane: &[String]| {
        lane.iter()
            .any(|bar| bar.contains(|mark| !matches!(mark, '.' | ' ' | '|')))
    };
    let pattern = |lane: &[String]| match lane {
        [first, second] if first == second => json!(first),
        _ => json!(lane.join(" || ")),
    };
    let sounding = lanes
        .iter()
        .filter(|(_, lane)| sounds(&lane[bars.clone()]))
        .map(|(id, lane)| (id.clone(), pattern(&lane[bars.clone()])))
        .collect::<Map<_, _>>();
    if sounding.is_empty() {
        return lanes
            .iter()
            .take(1)
            .map(|(id, lane)| (id.clone(), json!(lane[bars.clone()].join(" || "))))
            .collect();
    }
    sounding
}

/// Returns the length of the smallest unit that repeats over `count` bars.
fn period(count: usize, same: impl Fn(usize, usize) -> bool) -> usize {
    (1..count)
        .find(|period| {
            count.is_multiple_of(*period) && (*period..count).all(|bar| same(bar, bar % period))
        })
        .unwrap_or(count)
}

/// Writes the cells of one bar with a space at every beat of its meter and `|`
/// at the middle of a complete bar that has one.
fn bar_text(section: &SongSection, ppq: u32, bar: usize, cells: &[char]) -> String {
    let (numerator, denominator) = section.meter;
    let beat = usize::from(16 / denominator).max(1);
    let complete = section.bar_lengths[bar] == section.full_bar_ticks(ppq);
    let middle = (complete && numerator >= 4 && numerator.is_multiple_of(2))
        .then_some(usize::from(numerator / 2));
    let mut text = String::new();
    for (index, cells) in cells.chunks(beat).enumerate() {
        if middle == Some(index) {
            text.push_str(" | ");
        } else if index > 0 {
            text.push(' ');
        }
        text.extend(cells);
    }
    text
}

/// The material every section of the song is rendered from.
struct Performance {
    voices: BTreeMap<TrackId, Vec<Vec<ChordEvent>>>,
    hits: BTreeMap<TrackId, Vec<Hit>>,
    /// Performance controls joined into ramps, in time order.
    motions: BTreeMap<TrackId, Vec<ControlMotion>>,
}

/// Collects the playable notes, drum hits, and performance controls of every Track.
fn performance(export: &mut Export<'_>) -> Result<Performance, ExportError> {
    let tracks = &export.tracks;
    let session = export.session;
    let kits = &export.kits;
    let catalog = export.catalog;
    let data_root = export.data_root;
    let song_end = export.sections.last().map_or(0, |section| section.end_tick);
    let omissions = &mut export.omissions;
    let mut voices = BTreeMap::new();
    let mut hits = BTreeMap::new();
    let mut motions = BTreeMap::new();
    for track in tracks {
        let rules = note_rules(catalog, data_root, track)?;
        match &track.role {
            TrackRole::Instrument => {
                let mut notes = Vec::new();
                for clip in clips_for(session, &track.track.id) {
                    if clip.muted {
                        continue;
                    }
                    for note in &clip.notes {
                        let note = Note {
                            start: clip.start_tick.0 + note.start_tick.0,
                            end: clip.start_tick.0 + note.start_tick.0 + note.duration_ticks,
                            midi: note.note,
                            velocity: note.velocity,
                        };
                        if playable(omissions, track, rules.as_ref(), note) {
                            notes.push(note);
                        }
                    }
                }
                voices.insert(track.track.id.clone(), assign_voices(notes));
            }
            TrackRole::Kit(kit) => {
                let members = kits.get(kit).map(Vec::as_slice).unwrap_or_default();
                let mut list = Vec::new();
                for clip in clips_for(session, &track.track.id) {
                    if clip.muted {
                        continue;
                    }
                    for note in &clip.notes {
                        let note = Note {
                            start: clip.start_tick.0 + note.start_tick.0,
                            end: clip.start_tick.0 + note.start_tick.0 + note.duration_ticks,
                            midi: note.note,
                            velocity: note.velocity,
                        };
                        if !playable(omissions, track, rules.as_ref(), note) {
                            continue;
                        }
                        let part = members
                            .iter()
                            .find(|member| member.trigger == note.midi)
                            .expect("every kit trigger has a member")
                            .id
                            .clone();
                        list.push(Hit {
                            part,
                            start: note.start,
                            length: note.end - note.start,
                            velocity: note.velocity,
                        });
                    }
                }
                list.sort_by_key(|hit| (hit.start, hit.part.clone(), hit.velocity));
                hits.insert(track.track.id.clone(), list);
            }
            TrackRole::Audio => {}
        }
        let points = control_points(session, track);
        let mut track_motions = coalesce(&points, export.ppq, &export.sections);
        track_motions.extend(parameter_motions(session, track, song_end, omissions));
        track_motions.sort_by_key(|motion| (motion.tick, motion.order));
        motions.insert(track.track.id.clone(), track_motions);
    }
    Ok(Performance {
        voices,
        hits,
        motions,
    })
}

/// Collects the control values of one Track, ordered by kind, then by time.
fn control_points(session: &CreativeSession, track: &ExportTrack<'_>) -> Vec<(u64, u32, Point)> {
    let vst3 = instrument_of(track.track).is_some_and(|instrument| instrument.as_vst3().is_some());
    let mut points = Vec::new();
    for clip in clips_for(session, &track.track.id) {
        if clip.muted {
            continue;
        }
        for event in &clip.instrument_control_events {
            let point = match event.kind {
                InstrumentControlEventKind::ControlChange { number, value } => {
                    Point::cc(number, value)
                }
                InstrumentControlEventKind::PitchBend { value } => {
                    Point::value(PointKind::PitchBend, value)
                }
                InstrumentControlEventKind::ModWheel { value } => {
                    Point::value(PointKind::ModWheel, value)
                }
                InstrumentControlEventKind::Aftertouch { value } => {
                    Point::value(PointKind::Aftertouch, value)
                }
                InstrumentControlEventKind::KeySwitch { .. }
                | InstrumentControlEventKind::SustainPedal { .. }
                | InstrumentControlEventKind::ParameterChange { .. }
                | InstrumentControlEventKind::ParameterRamp { .. } => continue,
            };
            points.push((clip.start_tick.0 + event.tick.0, event.source_order, point));
        }
        if !vst3 {
            continue;
        }
        for event in &clip.events {
            if event.kind == riffra_core::MidiEventKind::ControlChange {
                points.push((
                    clip.start_tick.0 + event.tick.0,
                    u32::MAX,
                    Point::cc(event.data1, event.data2),
                ));
            }
        }
    }
    points.sort_by_key(|(tick, order, point)| (point.kind, *tick, *order));
    points
}

/// Collects the parameter movements of one Track that the Score can hold.
fn parameter_motions(
    session: &CreativeSession,
    track: &ExportTrack<'_>,
    song_end: u64,
    omissions: &mut Vec<ScoreExportOmission>,
) -> Vec<ControlMotion> {
    let vst3 = instrument_of(track.track).is_some_and(|instrument| instrument.as_vst3().is_some());
    let mut parameters: BTreeMap<&str, Vec<ControlMotion>> = BTreeMap::new();
    for clip in clips_for(session, &track.track.id) {
        if clip.muted {
            continue;
        }
        for event in &clip.instrument_control_events {
            let (parameter, from, to, duration) = match &event.kind {
                InstrumentControlEventKind::ParameterChange {
                    parameter,
                    native_value,
                } => (parameter, *native_value, None, 0),
                InstrumentControlEventKind::ParameterRamp {
                    parameter,
                    from_value,
                    to_value,
                    duration_ticks,
                } => (parameter, *from_value, Some(*to_value), *duration_ticks),
                InstrumentControlEventKind::KeySwitch { .. }
                | InstrumentControlEventKind::SustainPedal { .. }
                | InstrumentControlEventKind::ControlChange { .. }
                | InstrumentControlEventKind::PitchBend { .. }
                | InstrumentControlEventKind::ModWheel { .. }
                | InstrumentControlEventKind::Aftertouch { .. } => continue,
            };
            parameters
                .entry(parameter)
                .or_default()
                .push(ControlMotion {
                    tick: clip.start_tick.0 + event.tick.0,
                    order: event.source_order,
                    target: AutomationTarget::Parameter(parameter.clone()),
                    from,
                    to,
                    duration,
                });
        }
    }
    let mut result = Vec::new();
    for (parameter, mut motions) in parameters {
        motions.sort_by_key(|motion| (motion.tick, motion.order));
        let starts = motions.iter().map(|motion| motion.tick).collect::<Vec<_>>();
        for (index, motion) in motions.into_iter().enumerate() {
            let next = starts.get(index + 1).copied();
            // A value replaced at its own tick is never heard, and the Score cannot hold both.
            if next == Some(motion.tick) {
                continue;
            }
            let end = motion.tick + motion.duration;
            let reason = if vst3 {
                "the Score cannot change a VST3 instrument parameter"
            } else if end > song_end {
                "a parameter ramp runs past the end of the song"
            } else if next.is_some_and(|next| next < end) {
                "another control replaces this ramp before it ends"
            } else {
                result.push(motion);
                continue;
            };
            omit(
                omissions,
                format!("track \"{}\" / parameter {parameter}", track.track.name),
                reason,
            );
        }
    }
    result
}

/// Resolves the definition that will be written for one Track.
///
/// The Score reads built-in presets from the catalog and user snapshots from
/// the package copied into the song folder, so note rules come from those
/// sources rather than the canonical `definition_json` copy.
fn note_rules(
    catalog: &BuiltInInstrumentCatalog,
    data_root: &Path,
    track: &ExportTrack<'_>,
) -> Result<Option<Value>, ExportError> {
    let Some(instrument) = instrument_of(track.track) else {
        return Ok(None);
    };
    let TrackInstrumentSource::Internal { resource, .. } = &instrument.source else {
        return Ok(None);
    };
    match resource {
        InternalInstrumentResource::BuiltInPreset { preset_id } => {
            let definition = catalog.resolve(preset_id).map_err(|error| {
                ExportError::new(format!("built-in preset {preset_id}: {error}"))
            })?;
            parse_definition(
                &format!("built-in preset {preset_id}"),
                &definition.definition_json,
            )
            .map(Some)
        }
        InternalInstrumentResource::UserSnapshot { snapshot_id, .. } => {
            let path = data_root
                .join("project-instruments")
                .join(snapshot_id)
                .join("definition.json");
            let text = std::fs::read_to_string(&path).map_err(|error| {
                ExportError::new(format!(
                    "user instrument {snapshot_id} definition could not be read: {error}"
                ))
            })?;
            parse_definition(&format!("user instrument {snapshot_id}"), &text).map(Some)
        }
    }
}

fn parse_definition(description: &str, text: &str) -> Result<Value, ExportError> {
    let definition: Value = serde_json::from_str(text).map_err(|error| {
        ExportError::new(format!("{description} definition is invalid: {error}"))
    })?;
    if definition["layers"].as_array().is_none() {
        return Err(ExportError::new(format!(
            "{description} definition has no layers"
        )));
    }
    Ok(definition)
}

/// Reports whether one note can trigger the instrument.
fn playable(
    omissions: &mut Vec<ScoreExportOmission>,
    track: &ExportTrack<'_>,
    definition: Option<&Value>,
    note: Note,
) -> bool {
    let Some(definition) = definition else {
        return true;
    };
    if let Err(reason) =
        crate::score_yaml::import::validate_note(definition, note.midi, note.velocity)
    {
        omit(
            omissions,
            format!(
                "track \"{}\" / note {} at tick {}",
                track.track.name, note.midi, note.start
            ),
            reason,
        );
        return false;
    }
    true
}

/// Groups simultaneous same-duration notes into chord events, then splits
/// the events into voices, using the lowest free voice for each onset.
fn assign_voices(mut notes: Vec<Note>) -> Vec<Vec<ChordEvent>> {
    notes.sort_by_key(|note| (note.start, note.end, note.midi, note.velocity));
    let events: Vec<ChordEvent> = notes
        .into_iter()
        .fold(Vec::new(), |mut events: Vec<ChordEvent>, note| {
            match events.last_mut().filter(|event| {
                event.start == note.start
                    && event.end == note.end
                    && !event
                        .notes
                        .iter()
                        .any(|existing| existing.midi == note.midi)
            }) {
                Some(event) => event.notes.push(note),
                None => events.push(ChordEvent {
                    start: note.start,
                    end: note.end,
                    notes: vec![note],
                }),
            }
            events
        })
        .into_iter()
        .collect();
    let mut lanes: Vec<Vec<ChordEvent>> = Vec::new();
    for event in events {
        let lane = lanes
            .iter()
            .position(|lane| lane.last().is_none_or(|last| last.end <= event.start));
        match lane {
            Some(index) => lanes[index].push(event),
            None => lanes.push(vec![event]),
        }
    }
    lanes
}

fn build(
    export: &mut Export<'_>,
    section: &SongSection,
    performance: &Performance,
    articulations: &[Articulation],
) -> Result<Content, ExportError> {
    let audio = audio(export, section)?;
    let mut content = Content {
        tonic: section.tonic.clone(),
        scale: section.scale.clone(),
        audio,
        ..Content::default()
    };
    let tracks = &export.tracks;
    let session = export.session;
    let velocity = section_velocity(tracks, section, &performance.voices);
    let mut pedaled = BTreeSet::new();
    // Kit hits are collected first so one drum-grid velocity serves every kit
    // merged into the section's single drum definition.
    let mut kit_hits: BTreeMap<String, Vec<Hit>> = BTreeMap::new();
    for track in tracks {
        if let TrackRole::Kit(kit) = &track.role {
            let hits = performance
                .hits
                .get(&track.track.id)
                .map(|hits| {
                    hits.iter()
                        .filter(|hit| {
                            hit.start >= section.start_tick && hit.start < section.end_tick
                        })
                        .cloned()
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            if !hits.is_empty() {
                kit_hits.insert(kit.clone(), hits);
            }
        }
    }
    let all_hits: Vec<&Hit> = kit_hits.values().flatten().collect();
    let drum_base = drum_base_velocity(&all_hits);
    for track in tracks {
        match &track.role {
            TrackRole::Instrument => {
                let lanes = performance
                    .voices
                    .get(&track.track.id)
                    .map(Vec::as_slice)
                    .unwrap_or_default();
                let has_notes = lanes.iter().flatten().any(|event| {
                    event.start >= section.start_tick && event.start < section.end_tick
                });
                if !has_notes {
                    continue;
                }
                let velocity = velocity.unwrap_or(100);
                for (number, lane) in lanes.iter().enumerate() {
                    let part = if number == 0 {
                        track.id.clone()
                    } else {
                        format!("{}_{}", track.id, number + 1)
                    };
                    let local = lane
                        .iter()
                        .filter(|event| {
                            event.start >= section.start_tick && event.start < section.end_tick
                        })
                        .collect::<Vec<_>>();
                    if local.is_empty() {
                        continue;
                    }
                    let continuous = local
                        .iter()
                        .filter(|event| event.end <= section.end_tick)
                        .copied()
                        .collect::<Vec<_>>();
                    if !continuous.is_empty() {
                        content.parts.push(Part {
                            instrument: track.id.clone(),
                            part,
                            material: melody(section, export.ppq, &continuous, velocity),
                        });
                    }
                    for event in local.iter().filter(|event| event.end > section.end_tick) {
                        let name = crossing_name(&track.id, section, event);
                        let token = chord_token(
                            section,
                            &event.notes,
                            velocity,
                            steps(event.end - event.start, export.ppq),
                        );
                        if !content
                            .crossings
                            .iter()
                            .any(|(existing, _)| existing == &name)
                        {
                            content.crossings.push((name.clone(), vec![token]));
                        }
                        content.hits.push(json!({
                            "kind": "phrase",
                            "instrument": track.id,
                            "phrase": name,
                            "at": section.position(event.start, export.ppq),
                        }));
                    }
                }
                // A grid-aligned pedal belongs to the track's first part.
                if content.parts.iter().any(|part| part.part == track.id)
                    && let Some(bars) = pedal_bars(session, export.ppq, section, track)
                {
                    pedaled.insert(track.id.clone());
                    content.pedals.push((track.id.clone(), bars));
                }
            }
            TrackRole::Kit(kit) => {
                let Some(hits) = kit_hits.get(kit) else {
                    continue;
                };
                match drum_base.and_then(|base| {
                    drum_grid(section, export.ppq, hits, base).map(|grid| (grid, base))
                }) {
                    Some((drums, base)) => {
                        content.drums.extend(drums);
                        if base != velocity.unwrap_or(100) {
                            content.drum_velocity = Some(base);
                        }
                    }
                    None => {
                        for hit in hits {
                            content
                                .hits
                                .push(hit_event(section, export.ppq, &hit.part, hit));
                        }
                    }
                }
            }
            TrackRole::Audio => {}
        }
    }
    content.velocity = velocity;
    content.events = events(
        export,
        section,
        performance,
        articulations,
        &pedaled,
        &content.parts,
        &mut content.automations,
    );
    content.events.append(&mut content.hits);
    let (chords, omitted) = harmony(&session.arrangement.harmony_events, section, export.ppq);
    content.chords = chords;
    export.omissions.extend(omitted);
    if let Some(original) = export.original.as_ref() {
        content.notes = original
            .section_notes(&section.base)
            .filter(|notes| !notes.is_empty())
            .map(str::to_owned);
    }
    Ok(content)
}

/// Names the top-level phrase written for one section-crossing chord event.
fn crossing_name(instrument: &str, section: &SongSection, event: &ChordEvent) -> String {
    let midis = event
        .notes
        .iter()
        .map(|note| note.midi.to_string())
        .collect::<Vec<_>>()
        .join("-");
    format!(
        "{instrument}_x{}-{}_s{}",
        event.end - section.start_tick,
        midis,
        event.start - section.start_tick
    )
}

/// Returns the most common velocity of the section, preferring the lower one.
fn section_velocity(
    tracks: &[ExportTrack<'_>],
    section: &SongSection,
    voices: &BTreeMap<TrackId, Vec<Vec<ChordEvent>>>,
) -> Option<u8> {
    let mut counts = BTreeMap::new();
    for track in tracks {
        let TrackRole::Instrument = track.role else {
            continue;
        };
        let Some(lanes) = voices.get(&track.track.id) else {
            continue;
        };
        for event in lanes.iter().flatten() {
            if event.start < section.start_tick || event.start >= section.end_tick {
                continue;
            }
            for note in &event.notes {
                *counts.entry(note.velocity).or_insert(0usize) += 1;
            }
        }
    }
    counts
        .into_iter()
        .max_by_key(|(value, count)| (*count, std::cmp::Reverse(*value)))
        .map(|(value, _)| value)
}

/// Builds one bar list of phrase tokens for a voice.
fn melody(section: &SongSection, ppq: u32, events: &[&ChordEvent], velocity: u8) -> Vec<String> {
    let mut bars = Vec::new();
    for (index, start) in section.bar_starts.iter().enumerate() {
        let length = section.bar_lengths[index];
        let end = start + length;
        let mut segments = Vec::new();
        for event in events {
            if event.start >= end || event.end <= *start {
                continue;
            }
            let from = event.start.max(*start);
            let to = event.end.min(end);
            segments.push((from - start, to - from, *event, event.start < *start));
        }
        segments.sort_by_key(|(at, _, _, tie)| (*at, *tie));
        let mut tokens = Vec::new();
        let mut cursor = 0;
        for (at, length, event, tie) in segments {
            if at > cursor {
                tokens.push(format!(".:{}", steps(at - cursor, ppq)));
            }
            if tie {
                tokens.push(format!("-:{}", steps(length, ppq)));
            } else {
                tokens.push(chord_token(
                    section,
                    &event.notes,
                    velocity,
                    steps(length, ppq),
                ));
            }
            cursor = at + length;
        }
        if cursor < length {
            tokens.push(format!(".:{}", steps(length - cursor, ppq)));
        }
        bars.push(tokens.join(" "));
    }
    bars
}

/// Renders one pitched token, naming the velocity when it differs.
/// Simultaneous notes share one inline chord token `(t1 t2 ...)`.
fn chord_token(section: &SongSection, notes: &[Note], velocity: u8, length: String) -> String {
    let tone = |note: &Note| {
        let degree = degree(section, note.midi);
        if note.velocity == velocity {
            degree
        } else {
            format!("{degree}@{}", note.velocity)
        }
    };
    if notes.len() == 1 {
        format!("{}:{length}", tone(&notes[0]))
    } else {
        let tones = notes.iter().map(tone).collect::<Vec<_>>().join(" ");
        format!("({tones}):{length}")
    }
}

fn steps(ticks: u64, ppq: u32) -> String {
    fraction(&(to_quarters(ticks, ppq) * BigRational::from_integer(4.into())))
}

/// Maps a MIDI note to a degree token for its section.
fn degree(section: &SongSection, midi: u8) -> String {
    let tonic = syntax::tonic(&section.tonic).unwrap_or(0);
    let semitones = i32::from(midi) - (60 + tonic);
    let octave = semitones.div_euclid(12);
    let pitch = semitones.rem_euclid(12);
    let spelling = section
        .scale
        .as_deref()
        .and_then(syntax::degrees)
        .and_then(|scale| {
            scale.iter().find_map(|name| {
                (syntax::degree(name).ok()?.rem_euclid(12) == pitch).then(|| (*name).to_owned())
            })
        })
        .unwrap_or_else(|| CHROMATIC[pitch as usize].to_owned());
    match octave {
        0 => spelling,
        n if n > 0 => format!("{spelling}{}", "'".repeat(n as usize)),
        n => format!("{spelling}{}", ",".repeat((-n) as usize)),
    }
}

/// The base velocity `V` whose drum letters (`g`/`o`/`x`/`X` at
/// `V-55`/`V-30`/`V`/`V+20`) reproduce every hit velocity, if one exists.
fn drum_base_velocity(hits: &[&Hit]) -> Option<u8> {
    let first = hits.first()?;
    let velocity = i32::from(first.velocity);
    for base in [velocity, velocity - 20, velocity + 30, velocity + 55] {
        if !(1..=127).contains(&base) {
            continue;
        }
        if hits.iter().all(|hit| {
            let value = i32::from(hit.velocity);
            value == base - 55 || value == base - 30 || value == base || value == base + 20
        }) {
            return u8::try_from(base).ok();
        }
    }
    None
}

fn drum_grid(
    section: &SongSection,
    ppq: u32,
    hits: &[Hit],
    base_velocity: u8,
) -> Option<BTreeMap<String, Vec<String>>> {
    let cell = u64::from(section_cell(ppq)?);
    let base = i32::from(base_velocity);
    let mut grid: BTreeMap<String, Vec<Vec<char>>> = BTreeMap::new();
    for hit in hits {
        let value = i32::from(hit.velocity);
        let token = if value == base - 55 {
            'g'
        } else if value == base - 30 {
            'o'
        } else if value == base {
            'x'
        } else if value == base + 20 {
            'X'
        } else {
            return None;
        };
        let index = section
            .bar_starts
            .iter()
            .rposition(|start| *start <= hit.start)?;
        let bar_start = section.bar_starts[index];
        let cells = section.bar_lengths[index] / cell;
        if !section.bar_lengths[index].is_multiple_of(cell)
            || hit.length != cell
            || !(hit.start - bar_start).is_multiple_of(cell)
        {
            return None;
        }
        let column = usize::try_from((hit.start - bar_start) / cell).ok()?;
        if column >= usize::try_from(cells).ok()? {
            return None;
        }
        let bars = grid.entry(hit.part.clone()).or_insert_with(|| {
            section
                .bar_lengths
                .iter()
                .map(|length| vec!['.'; usize::try_from(length / cell).unwrap_or(0)])
                .collect()
        });
        if bars[index][column] != '.' {
            return None;
        }
        bars[index][column] = token;
    }
    Some(
        grid.into_iter()
            .map(|(part, bars)| (part, bar_texts(section, ppq, &bars)))
            .collect(),
    )
}

fn bar_texts(section: &SongSection, ppq: u32, bars: &[Vec<char>]) -> Vec<String> {
    bars.iter()
        .enumerate()
        .map(|(index, cells)| bar_text(section, ppq, index, cells))
        .collect()
}

/// Returns the drum cell length in ticks, or `None` when the clock has no
/// exact sixteenth-note grid.
fn section_cell(ppq: u32) -> Option<u32> {
    ppq.is_multiple_of(4).then_some(ppq / 4)
}

/// Renders one track's sustain events of a section as pedal bar patterns
/// when they sit on the sixteenth grid and the Score pedal semantics
/// (re-pedal release, automatic release at the part end) regenerate them
/// exactly.
fn pedal_bars(
    session: &riffra_core::CreativeSession,
    ppq: u32,
    section: &SongSection,
    track: &ExportTrack<'_>,
) -> Option<Vec<String>> {
    let cell = u64::from(section_cell(ppq)?);
    if section
        .bar_lengths
        .iter()
        .any(|length| !length.is_multiple_of(cell))
    {
        return None;
    }
    let mut events: Vec<(u64, u32, bool)> = Vec::new();
    for clip in clips_for(session, &track.track.id) {
        if clip.muted {
            continue;
        }
        for event in &clip.instrument_control_events {
            if let riffra_core::InstrumentControlEventKind::SustainPedal { down } = event.kind {
                let tick = clip.start_tick.0 + event.tick.0;
                if tick >= section.start_tick && tick < section.end_tick {
                    events.push((tick, event.source_order, down));
                }
            }
        }
    }
    if events.is_empty() {
        return None;
    }
    events.sort();
    // Cell placements: 'p' presses and '.' releases on the grid. Off-grid
    // releases are left to the re-pedal/automatic-release rules and are
    // verified by the simulation below.
    let mut placed: BTreeMap<u64, char> = BTreeMap::new();
    let mut down = false;
    for (tick, _, is_down) in &events {
        let aligned = section
            .bar_starts
            .iter()
            .any(|start| tick >= start && (tick - start).is_multiple_of(cell));
        if *is_down {
            if !aligned {
                return None;
            }
            placed.insert(*tick, 'p');
            down = true;
        } else if down && !aligned {
            continue;
        } else if aligned {
            placed.insert(*tick, '.');
            down = false;
        } else {
            return None;
        }
    }
    let mut bars: Vec<Vec<char>> = Vec::new();
    let mut held = false;
    for (index, start) in section.bar_starts.iter().enumerate() {
        let cells = usize::try_from(section.bar_lengths[index] / cell).ok()?;
        let mut row = Vec::with_capacity(cells);
        for column in 0..cells {
            let tick = start + column as u64 * cell;
            match placed.get(&tick) {
                Some('p') => {
                    row.push('p');
                    held = true;
                }
                Some(_) => {
                    row.push('.');
                    held = false;
                }
                None => row.push(if held { '-' } else { '.' }),
            }
        }
        bars.push(row);
    }
    // Simulate the Score pedal rules and compare with the original events.
    let lead = u64::from(ppq) / 32;
    let mut simulated: Vec<(u64, bool)> = Vec::new();
    let mut held = false;
    let mut last_press = 0;
    for (index, start) in section.bar_starts.iter().enumerate() {
        for (column, mark) in bars[index].iter().enumerate() {
            let tick = start + column as u64 * cell;
            match mark {
                'p' => {
                    if held {
                        simulated.push((last_press.max(tick.saturating_sub(lead)), false));
                    }
                    simulated.push((tick, true));
                    held = true;
                    last_press = tick;
                }
                '.' if held => {
                    simulated.push((tick, false));
                    held = false;
                }
                _ => {}
            }
        }
    }
    if held {
        simulated.push((last_press.max(section.end_tick.saturating_sub(lead)), false));
    }
    let original: Vec<(u64, bool)> = events
        .iter()
        .map(|(tick, _, down)| (*tick, *down))
        .collect();
    (simulated == original).then(|| {
        let mut bars = bar_texts(section, ppq, &bars);
        bars.truncate(period(bars.len(), |left, right| bars[left] == bars[right]));
        bars
    })
}

fn hit_event(section: &SongSection, ppq: u32, part: &str, hit: &Hit) -> Value {
    let mut value = json!({
        "kind": "hit",
        "instrument": part,
        "at": section.position(hit.start, ppq),
        "velocity": hit.velocity,
    });
    if hit.length != u64::from(ppq) / 4 {
        value["duration_steps"] = json!(steps(hit.length, ppq));
    }
    value
}

/// Builds the audio clip declarations of one section.
fn audio(
    export: &mut Export<'_>,
    section: &SongSection,
) -> Result<Vec<AudioDeclaration>, ExportError> {
    let mut result = Vec::new();
    let tracks = export
        .tracks
        .iter()
        .filter(|track| matches!(track.role, TrackRole::Audio))
        .map(|track| {
            (
                track.id.clone(),
                track.track.id.clone(),
                track.track.name.clone(),
            )
        })
        .collect::<Vec<_>>();
    for (instrument, track_id, track_name) in tracks {
        for clip in export
            .session
            .arrangement
            .audio_clips
            .iter()
            .filter(|clip| clip.track_id == track_id)
        {
            if clip.start_tick.0 < section.start_tick || clip.start_tick.0 >= section.end_tick {
                continue;
            }
            if !exportable_clip(export, clip, &track_name) {
                continue;
            }
            if clip.fade_shape != FadeShape::EqualPower {
                omit(
                    &mut export.omissions,
                    format!("clip \"{}\" / fade shape", clip.name),
                    "the Score only stores equal-power fades",
                );
            }
            let file = audio_file(export, clip)?;
            let rate = f64::from(clip.source_sample_rate);
            let mut body = json!({
                "instrument": instrument,
                "file": file,
                "at": section.position(clip.start_tick.0, export.ppq),
                "offset_seconds": clip.source_range.start as f64 / rate,
                "duration_seconds": clip.source_range.end.saturating_sub(clip.source_range.start) as f64 / rate,
                "gain_db": clip.gain_db,
                "pan": clip.pan,
            });
            for (key, fade) in [
                ("fade_in_seconds", &clip.fade_in),
                ("fade_out_seconds", &clip.fade_out),
            ] {
                if fade.frames > 0 {
                    body[key] = json!(fade.frames as f64 / f64::from(fade.sample_rate));
                }
            }
            result.push(AudioDeclaration {
                name: clip.name.clone(),
                body,
            });
        }
    }
    Ok(result)
}

/// Reports whether one audio clip can be written and reports the rest.
fn exportable_clip(export: &mut Export<'_>, clip: &AudioClip, track_name: &str) -> bool {
    if clip.muted {
        omit(
            &mut export.omissions,
            format!("clip \"{}\"", clip.name),
            "the clip is muted",
        );
        return false;
    }
    if clip.loop_enabled {
        omit(
            &mut export.omissions,
            format!("clip \"{}\"", clip.name),
            "the clip loops",
        );
        return false;
    }
    if clip.take_variant != riffra_core::AudioTakeVariant::Raw {
        omit(
            &mut export.omissions,
            format!("clip \"{}\"", clip.name),
            "the clip uses a processed take",
        );
        return false;
    }
    let source_frames = u128::from(
        clip.source_range
            .end
            .saturating_sub(clip.source_range.start),
    );
    let source_rate = u128::from(clip.source_sample_rate);
    let timeline_frames = u128::from(clip.timeline_duration.frames);
    let timeline_rate = u128::from(clip.timeline_duration.sample_rate);
    if source_rate == 0
        || timeline_rate == 0
        || source_frames.saturating_mul(timeline_rate)
            != timeline_frames.saturating_mul(source_rate)
    {
        omit(
            &mut export.omissions,
            format!(
                "track \"{track_name}\" / clip \"{}\" / playback length",
                clip.name
            ),
            "the clip plays for a different length than its source",
        );
    }
    true
}

/// Registers the WAV of one asset once and returns its Score path.
fn audio_file(export: &mut Export<'_>, clip: &AudioClip) -> Result<String, ExportError> {
    if let Some(file) = export.audio_files.get(&clip.asset_id) {
        return Ok(file.clone());
    }
    let Some(asset) = riffra_host::load(export.db, &clip.asset_id)
        .map_err(|error| ExportError::new(format!("asset could not be read: {error}")))?
    else {
        return Err(ExportError::new(format!(
            "clip \"{}\" references a missing asset",
            clip.name
        )));
    };
    let Some(location) = riffra_host::resolve_content_location(export.db, &clip.asset_id)
        .map_err(|error| ExportError::new(format!("asset could not be read: {error}")))?
    else {
        return Err(ExportError::new(format!(
            "clip \"{}\" references a missing file",
            clip.name
        )));
    };
    let name = file_identifier(&asset.name);
    let mut relative = format!("audio/{name}.wav");
    let mut number = 2;
    while export.files.contains_key(&relative) {
        relative = format!("audio/{name}_{number}.wav");
        number += 1;
    }
    add_file(
        export,
        relative.clone(),
        ExportFile::Copy(PathBuf::from(location)),
    )?;
    export
        .audio_files
        .insert(clip.asset_id.clone(), relative.clone());
    Ok(relative)
}

/// Renders every performance control of one section.
fn events(
    export: &mut Export<'_>,
    section: &SongSection,
    performance: &Performance,
    articulations: &[Articulation],
    pedaled: &BTreeSet<String>,
    parts: &[Part],
    automations: &mut BTreeMap<String, Map<String, Value>>,
) -> Vec<Value> {
    let session = export.session;
    let tracks = &export.tracks;
    let ppq = export.ppq;
    let omissions = &mut export.omissions;
    let mut events: Vec<(u64, u32, Value)> = Vec::new();
    for track in tracks {
        let kit = matches!(track.role, TrackRole::Kit(_));
        if matches!(track.role, TrackRole::Audio) {
            continue;
        }
        let vst3 =
            instrument_of(track.track).is_some_and(|instrument| instrument.as_vst3().is_some());
        let mut controls: Vec<(u64, u32, InstrumentControlEventKind)> = Vec::new();
        for clip in clips_for(session, &track.track.id) {
            if clip.muted {
                continue;
            }
            for event in &clip.instrument_control_events {
                let tick = clip.start_tick.0 + event.tick.0;
                if tick >= section.start_tick && tick < section.end_tick {
                    controls.push((tick, event.source_order, event.kind.clone()));
                }
            }
            for event in &clip.events {
                let tick = clip.start_tick.0 + event.tick.0;
                if tick < section.start_tick || tick >= section.end_tick {
                    continue;
                }
                if event.kind == riffra_core::MidiEventKind::ControlChange {
                    if !vst3 {
                        omit(
                            omissions,
                            format!(
                                "track \"{}\" / clip \"{}\" / MIDI CC at tick {tick}",
                                track.track.name, clip.name
                            ),
                            "the Score cannot send MIDI CC to a built-in instrument",
                        );
                        continue;
                    }
                    if event.channel != 1 {
                        omit(
                            omissions,
                            format!(
                                "track \"{}\" / clip \"{}\" / MIDI CC at tick {tick}",
                                track.track.name, clip.name
                            ),
                            format!(
                                "the Score cannot store MIDI channel {}; the CC is written on channel 1",
                                event.channel
                            ),
                        );
                    }
                } else {
                    omit(
                        omissions,
                        format!("track \"{}\" / MIDI event", track.track.name),
                        "the Score cannot express this MIDI event",
                    );
                }
            }
        }
        controls.sort_by_key(|(tick, order, _)| (*tick, *order));
        let motions = performance.motions[&track.track.id]
            .iter()
            .filter(|motion| motion.tick >= section.start_tick && motion.tick < section.end_tick)
            .collect::<Vec<_>>();
        for (tick, order, control) in controls {
            match control {
                InstrumentControlEventKind::KeySwitch { .. } => {
                    if kit {
                        omit(
                            omissions,
                            format!("track \"{}\" / control", track.track.name),
                            "the Score cannot send articulation key switches to a kit track",
                        );
                    }
                }
                InstrumentControlEventKind::ControlChange { .. }
                | InstrumentControlEventKind::PitchBend { .. }
                | InstrumentControlEventKind::ModWheel { .. }
                | InstrumentControlEventKind::Aftertouch { .. }
                | InstrumentControlEventKind::ParameterChange { .. }
                | InstrumentControlEventKind::ParameterRamp { .. } => {}
                InstrumentControlEventKind::SustainPedal { down } => {
                    if pedaled.contains(&track.id) {
                        continue;
                    }
                    events.push((
                        tick,
                        order,
                        json!({
                            "kind": "sustain",
                            "instrument": track.id,
                            "at": section.position(tick, ppq),
                            "down": down,
                        }),
                    ));
                }
            }
        }
        let mut groups: BTreeMap<AutomationTarget, Vec<&ControlMotion>> = BTreeMap::new();
        for &motion in &motions {
            groups
                .entry(motion.target.clone())
                .or_default()
                .push(motion);
        }
        let part = parts.iter().find(|part| part.instrument == track.id);
        let mut converted = BTreeSet::new();
        if let Some(part) = part {
            for (target, group) in &groups {
                if automation_eligible(section, group) {
                    let value = automation_value(section, ppq, group);
                    automations
                        .entry(part.part.clone())
                        .or_default()
                        .insert(target.key(), value);
                    converted.insert(target.clone());
                }
            }
        }
        for motion in motions {
            if converted.contains(&motion.target) {
                continue;
            }
            events.push((
                motion.tick,
                motion.order,
                control_event(section, ppq, &track.id, motion),
            ));
        }
        for articulation in articulations
            .iter()
            .filter(|articulation| articulation.instrument == track.id)
        {
            let start = articulation.start.max(section.start_tick);
            let end = articulation.end.min(section.end_tick);
            if end <= start {
                continue;
            }
            events.push((
                start,
                articulation.order,
                json!({
                    "kind": "articulation",
                    "instrument": track.id,
                    "name": articulation.name,
                    "at": section.position(start, ppq),
                    "duration_quarters": rational(end - start, ppq),
                }),
            ));
        }
    }
    events.sort_by_key(|(tick, order, _)| (*tick, *order));
    events.into_iter().map(|(_, _, event)| event).collect()
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum PointKind {
    ModWheel,
    Aftertouch,
    PitchBend,
    Cc(u8),
}

impl PointKind {
    fn control(self) -> String {
        match self {
            Self::Cc(number) => format!("cc:{number}"),
            Self::ModWheel | Self::Aftertouch | Self::PitchBend => self.name().into(),
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::ModWheel => "mod_wheel",
            Self::Aftertouch => "aftertouch",
            Self::PitchBend => "pitch_bend",
            Self::Cc(_) => "cc",
        }
    }
}

#[derive(Clone, Copy)]
struct Point {
    kind: PointKind,
    value: f32,
}

impl Point {
    fn value(kind: PointKind, value: f32) -> Self {
        Self { kind, value }
    }

    fn cc(number: u8, value: u8) -> Self {
        Self {
            kind: PointKind::Cc(number),
            value: f32::from(value),
        }
    }

    /// Returns whether the Score expands this control as an integer CC.
    fn is_cc(self) -> bool {
        matches!(self.kind, PointKind::Cc(_))
    }
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
enum AutomationTarget {
    Point(PointKind),
    Parameter(String),
}

impl AutomationTarget {
    fn key(&self) -> String {
        match self {
            Self::Point(kind) => kind.control(),
            Self::Parameter(parameter) => parameter.clone(),
        }
    }
}

#[derive(Clone)]
struct ControlMotion {
    tick: u64,
    order: u32,
    target: AutomationTarget,
    from: f32,
    to: Option<f32>,
    duration: u64,
}

fn control_event(
    section: &SongSection,
    ppq: u32,
    instrument: &str,
    motion: &ControlMotion,
) -> Value {
    let body = match (&motion.target, motion.to) {
        (AutomationTarget::Point(kind), None) => point_body(Point::value(*kind, motion.from)),
        (AutomationTarget::Point(kind), Some(to)) => {
            let (from_value, to_value) = if matches!(kind, PointKind::Cc(_)) {
                (json!(motion.from as u8), json!(to as u8))
            } else {
                (json!(motion.from), json!(to))
            };
            json!({
                "kind": "automation",
                "control": kind.control(),
                "from_value": from_value,
                "to_value": to_value,
                "duration_quarters": rational(motion.duration, ppq),
            })
        }
        (AutomationTarget::Parameter(parameter), None) => json!({
            "kind": "parameter_change",
            "parameter": parameter,
            "native_value": motion.from,
        }),
        (AutomationTarget::Parameter(parameter), Some(to)) => json!({
            "kind": "automation",
            "parameter": parameter,
            "from_value": motion.from,
            "to_value": to,
            "duration_quarters": rational(motion.duration, ppq),
        }),
    };
    point_json(section, ppq, motion.tick, instrument, &body)
}

/// Joins point runs the Score expands back to the same events.
///
/// `points` are ordered by kind, then by time. A run ends at a section end,
/// because a Score ramp cannot cross it.
fn coalesce(
    points: &[(u64, u32, Point)],
    ppq: u32,
    sections: &[SongSection],
) -> Vec<ControlMotion> {
    let step = if ppq.is_multiple_of(64) {
        u64::from(ppq) / 64
    } else {
        0
    };
    let mut run_end = vec![0; points.len()];
    for index in (0..points.len()).rev() {
        let (tick, _, point) = points[index];
        run_end[index] = match points.get(index + 1) {
            Some((next, _, following))
                if step > 0
                    && following.kind == point.kind
                    && *next > tick
                    && (point.is_cc() || *next - tick <= step) =>
            {
                if sections.iter().any(|section| section.end_tick == *next) {
                    index + 1
                } else {
                    run_end[index + 1]
                }
            }
            _ => index,
        };
    }
    let mut result: Vec<ControlMotion> = Vec::new();
    let mut index = 0;
    while index < points.len() {
        let mut end = index;
        if run_end[index] > index {
            let limit = if points[index].2.is_cc() {
                run_end[index].min(index + 128)
            } else {
                geometric_limit(points, index, run_end[index])
            };
            end = (index + 1..=limit)
                .rev()
                .find(|end| {
                    let run = &points[index..=*end];
                    linear_at_end(run) && matches(run, step)
                })
                .unwrap_or(index);
        }
        let (tick, order, point) = points[index];
        let target = AutomationTarget::Point(point.kind);
        // A value replaced at its own tick is never heard, and the Score cannot hold both.
        if result.last().is_some_and(|previous| {
            previous.to.is_none() && previous.tick == tick && previous.target == target
        }) {
            result.pop();
        }
        result.push(ControlMotion {
            tick,
            order,
            target,
            from: point.value,
            to: (end > index).then(|| points[end].2.value),
            duration: points[end].0 - tick,
        });
        index = end + 1;
    }
    result
}

fn automation_eligible(section: &SongSection, motions: &[&ControlMotion]) -> bool {
    section.meter.1 <= 16
        && motions.iter().all(|motion| {
            motion.tick >= section.start_tick
                && motion.tick < section.end_tick
                && motion.tick + motion.duration <= section.end_tick
        })
        && motions.windows(2).all(|pair| {
            pair[0].tick < pair[1].tick && pair[0].tick + pair[0].duration <= pair[1].tick
        })
}

fn automation_value(section: &SongSection, ppq: u32, motions: &[&ControlMotion]) -> Value {
    if motions.len() == 1 && motions[0].to.is_none() && motions[0].tick == section.start_tick {
        return serde_json::from_str(&motions[0].from.to_string())
            .expect("finite f32 formats as a number");
    }
    let pieces = automation_pieces(section, ppq, motions);
    let mut elements = Vec::new();
    let mut element = Vec::new();
    let mut element_start_bar = 0usize;
    for (start, token) in pieces {
        if start != section.start_tick
            && let Some(bar_index) = section.bar_starts.iter().position(|bar| *bar == start)
        {
            if bar_index.saturating_sub(element_start_bar) >= 4 {
                elements.push(element.join(" "));
                element.clear();
                element_start_bar = bar_index;
            } else {
                element.push("||".into());
            }
        }
        element.push(token);
    }
    if !element.is_empty() {
        elements.push(element.join(" "));
    }
    if elements.len() == 1 {
        Value::String(elements.remove(0))
    } else {
        Value::Array(elements.into_iter().map(Value::String).collect())
    }
}

fn automation_pieces(
    section: &SongSection,
    ppq: u32,
    motions: &[&ControlMotion],
) -> Vec<(u64, String)> {
    let mut pieces = Vec::new();
    let mut cursor = section.start_tick;
    for (index, motion) in motions.iter().enumerate() {
        if motion.tick > cursor {
            holds(&mut pieces, section, ppq, cursor, motion.tick);
        }
        match motion.to {
            Some(to) => {
                let end = motion.tick + motion.duration;
                pieces.push((
                    motion.tick,
                    format!("{}->{}:{}", motion.from, to, steps(motion.duration, ppq)),
                ));
                cursor = end;
            }
            None => {
                let next = motions
                    .get(index + 1)
                    .map_or(section.end_tick, |next| next.tick);
                let boundary = section
                    .bar_starts
                    .iter()
                    .copied()
                    .find(|bar| *bar > motion.tick)
                    .unwrap_or(section.end_tick);
                let end = next.min(boundary).min(section.end_tick);
                pieces.push((
                    motion.tick,
                    format!("{}:{}", motion.from, steps(end - motion.tick, ppq)),
                ));
                cursor = end;
            }
        }
    }
    if cursor < section.end_tick {
        holds(&mut pieces, section, ppq, cursor, section.end_tick);
    }
    pieces
}

fn holds(pieces: &mut Vec<(u64, String)>, section: &SongSection, ppq: u32, from: u64, to: u64) {
    let mut start = from;
    while start < to {
        let end = section
            .bar_starts
            .iter()
            .copied()
            .find(|bar| *bar > start && *bar < to)
            .unwrap_or(to);
        pieces.push((start, format!("-:{}", steps(end - start, ppq))));
        start = end;
    }
}

/// Narrows a run to the prefix one straight line can describe.
///
/// A longer ramp that starts at the same point must stay on the line through
/// the current end, so a point that leaves it ends every possible match.
fn geometric_limit(points: &[(u64, u32, Point)], start: usize, limit: usize) -> usize {
    let first = points[start].2;
    let mut end = start + 1;
    while end < limit {
        let last = points[end].2;
        let next = points[end + 1].2;
        let ratio =
            (points[end + 1].0 - points[start].0) as f64 / (points[end].0 - points[start].0) as f64;
        let expected = crate::score::ramp_value(first.value, last.value, ratio);
        let scale = first
            .value
            .abs()
            .max(last.value.abs())
            .max(next.value.abs())
            .max(1.0);
        if (next.value - expected).abs() > 16.0 * f32::EPSILON * scale {
            break;
        }
        end += 1;
    }
    end
}

/// Renders one control that is not an automation run.
fn point_body(point: Point) -> Value {
    let mut body = json!({
        "kind": point.kind.name(),
        "value": point.value,
    });
    if let PointKind::Cc(number) = point.kind {
        body["kind"] = json!("cc");
        body["number"] = json!(number);
        body["value"] = json!(point.value as u8);
    }
    body
}

fn point_json(section: &SongSection, ppq: u32, tick: u64, instrument: &str, body: &Value) -> Value {
    let mut body = body.clone();
    body["instrument"] = json!(instrument);
    body["at"] = section.position(tick, ppq);
    body
}

/// The ramp value at one tick, using the Score importer's arithmetic.
fn ramp_value(start: u64, end: u64, tick: u64, from: f32, to: f32) -> f32 {
    if tick <= start {
        return from;
    }
    if tick >= end {
        return to;
    }
    let ratio = (tick - start) as f64 / (end - start) as f64;
    crate::score::ramp_value(from, to, ratio)
}

/// The integer CC value at one tick, using the Score importer's rounding.
fn cc_ramp_value(start: u64, end: u64, tick: u64, from: u8, to: u8) -> u8 {
    ramp_value(start, end, tick, f32::from(from), f32::from(to)).round() as u8
}

/// Rejects a candidate whose last interior point is off the ramp.
fn linear_at_end(points: &[(u64, u32, Point)]) -> bool {
    let Some(interior) = points.len().checked_sub(2) else {
        return false;
    };
    if interior == 0 {
        return true;
    }
    let first = points[0];
    let last = points[points.len() - 1];
    let point = points[interior];
    if first.2.is_cc() {
        cc_ramp_value(
            first.0,
            last.0,
            point.0,
            first.2.value as u8,
            last.2.value as u8,
        ) == point.2.value as u8
    } else {
        ramp_value(first.0, last.0, point.0, first.2.value, last.2.value).to_bits()
            == point.2.value.to_bits()
    }
}

/// Reports whether a run re-expands to exactly its own points.
fn matches(points: &[(u64, u32, Point)], step: u64) -> bool {
    let (start, _, first) = points[0];
    let (end, _, last) = points[points.len() - 1];
    if first.is_cc() && first.value == last.value {
        return false;
    }
    let mut recorded = points.iter();
    let mut previous = None;
    let mut cursor = start;
    loop {
        let value = if first.is_cc() {
            f32::from(cc_ramp_value(
                start,
                end,
                cursor,
                first.value as u8,
                last.value as u8,
            ))
        } else {
            ramp_value(start, end, cursor, first.value, last.value)
        };
        if !first.is_cc() || cursor == end || previous != Some(value) {
            if recorded
                .next()
                .is_none_or(|(tick, _, point)| *tick != cursor || point.value != value)
            {
                return false;
            }
            previous = Some(value);
        }
        if cursor == end {
            return recorded.next().is_none();
        }
        cursor = (cursor + step).min(end);
    }
}

/// Reconstructs articulation intervals from their key switch sends.
fn articulations(export: &mut Export<'_>) -> Vec<Articulation> {
    let mut result = Vec::new();
    let song_end = export.sections.last().map_or(0, |section| section.end_tick);
    let mut omissions = Vec::new();
    for track in &export.tracks {
        let TrackRole::Instrument = track.role else {
            continue;
        };
        let mut sends = Vec::new();
        for clip in clips_for(export.session, &track.track.id) {
            if clip.muted {
                continue;
            }
            for event in &clip.instrument_control_events {
                if let InstrumentControlEventKind::KeySwitch { note, mode, down } = event.kind {
                    sends.push((
                        clip.start_tick.0 + event.tick.0,
                        event.source_order,
                        note,
                        mode,
                        down,
                    ));
                }
            }
        }
        if sends.is_empty() {
            continue;
        }
        sends.sort_by_key(|(tick, order, note, _, down)| (*tick, *order, *note, *down));
        let Some(declarations) = track
            .source_id()
            .and_then(|id| {
                export
                    .original
                    .as_ref()
                    .and_then(|original| original.articulations(id))
            })
            .and_then(Value::as_object)
        else {
            for (_, _, note, _, _) in &sends {
                omissions.push(ScoreExportOmission {
                    subject: format!("track \"{}\" / key switch {note}", track.track.name),
                    message: "the articulation declaration is not available".into(),
                });
            }
            continue;
        };
        let named = declarations
            .iter()
            .filter_map(|(name, declaration)| {
                let note = declaration.get("keyswitch").and_then(Value::as_u64)?;
                let mode = match declaration.get("mode").and_then(Value::as_str)? {
                    "hold" => KeySwitchMode::Hold,
                    "latch" => KeySwitchMode::Latch,
                    _ => return None,
                };
                Some((u8::try_from(note).ok()?, mode, name.clone()))
            })
            .collect::<Vec<_>>();
        let default = named
            .iter()
            .find(|(_, _, name)| name == "default")
            .map(|(note, _, _)| *note);
        let mut active: Option<(usize, u64, u32, KeySwitchMode, bool)> = None;
        let mut previous_end = None;
        let mut restored = false;
        let mut released = BTreeSet::new();
        for (tick, press_order, note, mode, down) in sends {
            let Some(position) = named.iter().position(|(candidate, candidate_mode, _)| {
                *candidate == note && *candidate_mode == mode
            }) else {
                omissions.push(ScoreExportOmission {
                    subject: format!("track \"{}\" / key switch {note}", track.track.name),
                    message: "no articulation declares this key switch".into(),
                });
                continue;
            };
            let is_default = default == Some(note);
            if !down {
                if mode == KeySwitchMode::Hold {
                    released.insert(note);
                }
                if let Some((active_position, press, order, _, same_hold_release)) = active.take() {
                    push_interval(
                        &mut result,
                        &mut omissions,
                        track,
                        &named[active_position].2,
                        order,
                        export.ppq,
                        press,
                        tick,
                        previous_end,
                        restored,
                        same_hold_release,
                    );
                    previous_end = Some(tick);
                    restored = false;
                }
                continue;
            }
            if is_default {
                if let Some((active_position, press, order, _, same_hold_release)) = active.take() {
                    push_interval(
                        &mut result,
                        &mut omissions,
                        track,
                        &named[active_position].2,
                        order,
                        export.ppq,
                        press,
                        tick,
                        previous_end,
                        restored,
                        same_hold_release,
                    );
                    previous_end = Some(tick);
                }
                restored = true;
                continue;
            }
            let same_hold_release = mode == KeySwitchMode::Hold && released.contains(&note);
            if let Some((active_position, press, order, _, released_before)) = active.take() {
                push_interval(
                    &mut result,
                    &mut omissions,
                    track,
                    &named[active_position].2,
                    order,
                    export.ppq,
                    press,
                    tick,
                    previous_end,
                    restored,
                    released_before,
                );
                previous_end = Some(tick);
            }
            active = Some((position, tick, press_order, mode, same_hold_release));
            restored = false;
            released.clear();
        }
        if let Some((position, press, order, _, _)) = active {
            push_interval(
                &mut result,
                &mut omissions,
                track,
                &named[position].2,
                order,
                export.ppq,
                press,
                song_end,
                previous_end,
                restored,
                false,
            );
        }
    }
    export.omissions.extend(omissions);
    result
}

#[allow(clippy::too_many_arguments)]
fn push_interval(
    result: &mut Vec<Articulation>,
    omissions: &mut Vec<ScoreExportOmission>,
    track: &ExportTrack<'_>,
    name: &str,
    order: u32,
    ppq: u32,
    press: u64,
    end: u64,
    previous_end: Option<u64>,
    restored: bool,
    same_hold_release: bool,
) {
    let Some(start) = interval_start(ppq, press, end, previous_end, restored, same_hold_release)
    else {
        omissions.push(ScoreExportOmission {
            subject: format!("track \"{}\" / articulation \"{name}\"", track.track.name),
            message: "a key switch interval is too short to express".into(),
        });
        return;
    };
    result.push(Articulation {
        instrument: track.id.clone(),
        name: name.to_owned(),
        start,
        end,
        order,
    });
}

fn interval_start(
    ppq: u32,
    press: u64,
    end: u64,
    previous_end: Option<u64>,
    restored: bool,
    same_hold_release: bool,
) -> Option<u64> {
    if press == 0 {
        return Some(0);
    }
    if previous_end == Some(press) && !restored && !same_hold_release {
        return Some(press);
    }
    let lead = press + u64::from(ppq) / 32;
    if end > lead {
        return Some(lead);
    }
    (end > press + 1).then(|| (press + end) / 2)
}

/// Renders the section harmony as time-grammar `chords` bars. Gaps become
/// explicit `NC` tokens so every bar is fully partitioned.
fn harmony(
    harmony_events: &[HarmonyEvent],
    section: &SongSection,
    ppq: u32,
) -> (Option<Vec<String>>, Vec<ScoreExportOmission>) {
    let mut omissions = Vec::new();
    let mut events = harmony_events
        .iter()
        .filter_map(|event| {
            let start = event.start_tick.0.max(section.start_tick);
            let end = event.end_tick.0.min(section.end_tick);
            (end > start).then_some((start, end, event))
        })
        .collect::<Vec<_>>();
    if events.is_empty() {
        return (None, omissions);
    }
    events.sort_by_key(|(start, _, _)| *start);
    let mut written = Vec::new();
    let mut previous: Option<(u64, &str)> = None;
    for (start, end, event) in events {
        if let Some((previous_end, previous_name)) = previous
            && start < previous_end
        {
            omit(
                &mut omissions,
                format!("harmony \"{}\"", event.chord.name),
                format!(
                    "the chord overlaps \"{previous_name}\" and cannot be written at the same time"
                ),
            );
            continue;
        }
        previous = Some((end, &event.chord.name));
        if let Some(chord) = chord(section, event) {
            written.push((start, end, chord));
        } else {
            omit(
                &mut omissions,
                format!("harmony \"{}\"", event.chord.name),
                "the chord cannot be written in Score notation",
            );
        }
    }
    if written.is_empty() {
        return (None, omissions);
    }
    // Partition the whole section into chord/`NC` segments.
    let mut segments: Vec<(u64, u64, String)> = Vec::new();
    let mut cursor = section.start_tick;
    for (start, end, chord) in &written {
        if *start > cursor {
            segments.push((cursor, *start, "NC".into()));
        }
        segments.push((*start, *end, chord.clone()));
        cursor = *end;
    }
    if cursor < section.end_tick {
        segments.push((cursor, section.end_tick, "NC".into()));
    }
    let bars = section
        .bar_starts
        .iter()
        .enumerate()
        .map(|(index, bar_start)| {
            let bar_end = bar_start + section.bar_lengths[index];
            let tokens = segments
                .iter()
                .filter_map(|(start, end, chord)| {
                    let from = (*start).max(*bar_start);
                    let to = (*end).min(bar_end);
                    (to > from).then(|| format!("{chord}:{}", steps(to - from, ppq)))
                })
                .collect::<Vec<_>>();
            tokens.join(" ")
        })
        .collect();
    (Some(bars), omissions)
}

/// Writes one harmony event as a Score chord, preferring its original spelling.
fn chord(section: &SongSection, event: &HarmonyEvent) -> Option<String> {
    if section.inherited && matches!(syntax::chord(&event.chord.name), Ok(Some(_))) {
        return Some(event.chord.name.clone());
    }
    let tonic = syntax::tonic(&section.tonic).ok()?;
    let root = i32::from(event.chord.root?.pitch_class());
    let bass = event
        .chord
        .bass
        .map_or(root, |bass| i32::from(bass.pitch_class()));
    let mut tones = BTreeSet::new();
    tones.insert(0_i32);
    for tone in &event.chord.tones {
        tones.insert((i32::from(tone.pitch_class()) - root).rem_euclid(12));
    }
    let bass_interval = (bass - root).rem_euclid(12);
    let mut without_bass = tones.clone();
    without_bass.remove(&bass_interval);
    let quality_of = |intervals: &BTreeSet<i32>| {
        let intervals = intervals.iter().copied().collect::<Vec<_>>();
        QUALITIES
            .iter()
            .find(|(_, semitones)| {
                let mut expected = semitones.to_vec();
                expected.sort_unstable();
                expected == intervals
            })
            .map(|(name, _)| *name)
    };
    let quality = if bass == root {
        quality_of(&tones)
    } else {
        quality_of(&without_bass).or_else(|| quality_of(&tones))
    }?;
    let root_degree = CHROMATIC[usize::try_from((root - tonic).rem_euclid(12)).ok()?];
    let bass_degree = CHROMATIC[usize::try_from((bass - tonic).rem_euclid(12)).ok()?];
    if bass == root {
        Some(format!("{root_degree}:{quality}"))
    } else {
        Some(format!("{root_degree}:{quality}/{bass_degree}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use riffra_core::{HarmonyChord, HarmonyEvent, MusicalNoteName, TimelineTick};

    fn note_name(name: &str) -> MusicalNoteName {
        MusicalNoteName::new(name).unwrap()
    }

    fn section() -> SongSection {
        SongSection {
            base: "verse".into(),
            name: "verse".into(),
            start_tick: 0,
            end_tick: 3840,
            bar_lengths: vec![1920, 1920],
            bar_starts: vec![0, 1920],
            meter: (4, 4),
            bpm: 120.0,
            tonic: "C".into(),
            scale: None,
            inherited: false,
        }
    }

    fn note(start: u64, end: u64, midi: u8) -> Note {
        Note {
            start,
            end,
            midi,
            velocity: 100,
        }
    }

    #[test]
    fn simultaneous_notes_share_one_chord_event_and_overlaps_split_voices() {
        let voices = assign_voices(vec![
            note(480, 960, 64),
            note(0, 960, 60),
            note(0, 960, 65),
            note(480, 1920, 71),
        ]);
        let midis = |voice: usize| {
            voices[voice]
                .iter()
                .flat_map(|event| event.notes.iter().map(|note| note.midi))
                .collect::<Vec<_>>()
        };
        assert_eq!(voices.len(), 3);
        assert_eq!(midis(0), [60, 65]);
        assert_eq!(midis(1), [64]);
        assert_eq!(midis(2), [71]);
    }

    #[test]
    fn phrases_tie_across_bar_lines_and_end_with_exact_rests() {
        let voices = assign_voices(vec![
            note(0, 960, 60),
            note(960, 2880, 64),
            note(2880, 3840, 67),
        ]);
        let events = voices[0].iter().collect::<Vec<_>>();
        let ticks = melody(&section(), 480, &events, 100);
        assert_eq!(ticks, ["1:8 3:8", "-:8 5:8"]);
    }

    #[test]
    fn degrees_use_the_scale_when_the_pitch_belongs_to_it() {
        let mut section = section();
        section.tonic = "A".into();
        section.scale = Some("aeolian".into());
        assert_eq!(degree(&section, 69), "1");
        assert_eq!(degree(&section, 71), "2");
        assert_eq!(degree(&section, 72), "b3");
        assert_eq!(degree(&section, 70), "b2");
        assert_eq!(degree(&section, 57), "1,");

        section.scale = None;
        section.tonic = "C".into();
        assert_eq!(degree(&section, 66), "#4");
        assert_eq!(degree(&section, 72), "1'");
    }

    #[test]
    fn duplicate_pitches_split_across_voices() {
        let notes = vec![
            Note {
                start: 0,
                end: 480,
                midi: 69,
                velocity: 100,
            },
            Note {
                start: 0,
                end: 480,
                midi: 69,
                velocity: 110,
            },
            Note {
                start: 0,
                end: 480,
                midi: 57,
                velocity: 100,
            },
        ];
        let lanes = assign_voices(notes);
        assert_eq!(lanes.len(), 2);
        assert_eq!(
            lanes
                .iter()
                .flatten()
                .map(|event| event.notes.len())
                .sum::<usize>(),
            3
        );
    }

    #[test]
    fn drum_grids_require_the_bar_grid_and_fall_back_to_hits() {
        let hits = vec![
            Hit {
                part: "kick".into(),
                start: 0,
                length: 120,
                velocity: 96,
            },
            Hit {
                part: "snare".into(),
                start: 960,
                length: 120,
                velocity: 116,
            },
        ];
        let grid = drum_grid(&section(), 480, &hits, 96).expect("the hits fall on the grid");
        assert_eq!(
            grid["kick"],
            ["x... .... | .... ....", ".... .... | .... ...."]
        );

        let mut off = hits;
        off[0].start = 60;
        off[0].length = 60;
        assert!(drum_grid(&section(), 480, &off, 96).is_none());
    }

    #[test]
    fn drum_grids_follow_the_meter_and_keep_every_hit() {
        let mut waltz = section();
        waltz.meter = (3, 8);
        waltz.end_tick = 1440;
        waltz.bar_lengths = vec![720, 720];
        waltz.bar_starts = vec![0, 720];
        let hits = vec![
            Hit {
                part: "kick".into(),
                start: 0,
                length: 120,
                velocity: 96,
            },
            Hit {
                part: "kick".into(),
                start: 480,
                length: 120,
                velocity: 96,
            },
            Hit {
                part: "snare".into(),
                start: 720,
                length: 120,
                velocity: 116,
            },
        ];
        let grid = drum_grid(&waltz, 480, &hits, 96).expect("3/8 has six sixteenth cells");
        assert_eq!(grid["kick"], ["x. .. x.", ".. .. .."]);
        assert_eq!(grid["snare"], [".. .. ..", "X. .. .."]);

        let mut repeated = hits.clone();
        repeated.push(Hit {
            part: "kick".into(),
            start: 0,
            length: 120,
            velocity: 64,
        });
        assert!(
            drum_grid(&waltz, 480, &repeated, 96).is_none(),
            "two hits in one cell cannot both be written"
        );

        let mut short = waltz.clone();
        short.bar_lengths = vec![720, 360];
        let short_hits = vec![
            Hit {
                part: "kick".into(),
                start: 0,
                length: 120,
                velocity: 96,
            },
            Hit {
                part: "snare".into(),
                start: 960,
                length: 120,
                velocity: 116,
            },
        ];
        let grid =
            drum_grid(&short, 480, &short_hits, 96).expect("a short bar keeps the cell length");
        assert_eq!(grid["snare"], [".. .. ..", ".. X"]);

        let mut off = hits;
        off[0].velocity = 100;
        assert!(drum_grid(&waltz, 480, &off, 96).is_none());
    }

    #[test]
    fn automation_runs_coalesce_only_when_the_expansion_matches() {
        let section = section();
        let points = [
            (0, 0, Point::value(PointKind::ModWheel, 0.0)),
            (15, 1, Point::value(PointKind::ModWheel, 0.5)),
            (30, 2, Point::value(PointKind::ModWheel, 1.0)),
        ];
        let events = coalesce(&points, 960, &[]);
        assert_eq!(events.len(), 1);
        let event = control_event(&section, 960, "lead", &events[0]);
        assert_eq!(event["kind"], "automation");
        assert_eq!(event["control"], "mod_wheel");

        let broken = [
            (0, 0, Point::value(PointKind::ModWheel, 0.0)),
            (15, 1, Point::value(PointKind::ModWheel, 0.9)),
            (30, 2, Point::value(PointKind::ModWheel, 1.0)),
        ];
        assert_eq!(coalesce(&broken, 960, &[]).len(), 2);

        let cc = [
            (0, 0, Point::cc(11, 0)),
            (15, 1, Point::cc(11, 64)),
            (30, 2, Point::cc(11, 127)),
        ];
        let events = coalesce(&cc, 960, &[]);
        assert_eq!(events.len(), 1);
        let event = control_event(&section, 960, "lead", &events[0]);
        assert_eq!(event["kind"], "automation");
        assert_eq!(event["control"], "cc:11");
        assert_eq!(event["from_value"], 0);
        assert_eq!(event["to_value"], 127);

        let off = [
            (0, 0, Point::cc(11, 0)),
            (15, 1, Point::cc(11, 63)),
            (30, 2, Point::cc(11, 127)),
        ];
        let events = coalesce(&off, 960, &[]);
        assert_eq!(events.len(), 2);
        let event = control_event(&section, 960, "lead", &events[0]);
        assert_eq!(event["from_value"], 0);
        assert_eq!(event["to_value"], 63);

        let repeated = [
            (0, 0, Point::cc(11, 0)),
            (15, 1, Point::cc(11, 0)),
            (30, 2, Point::cc(11, 127)),
        ];
        let events = coalesce(&repeated, 960, &[]);
        assert_eq!(events.len(), 2);
        assert_eq!(
            control_event(&section, 960, "lead", &events[0])["kind"],
            "cc"
        );
        assert_eq!(
            control_event(&section, 960, "lead", &events[1])["kind"],
            "automation"
        );
    }

    fn harmony_event(
        name: &str,
        tones: &[&str],
        root: &str,
        bass: &str,
        start: u64,
        end: u64,
    ) -> HarmonyEvent {
        HarmonyEvent {
            id: format!("harmony:{start}"),
            start_tick: TimelineTick(start),
            end_tick: TimelineTick(end),
            chord: HarmonyChord::from_explicit(
                tones.iter().map(|tone| note_name(tone)).collect(),
                Some(note_name(root)),
                Some(note_name(bass)),
                Some(name.into()),
            )
            .unwrap(),
        }
    }

    #[test]
    fn harmony_bars_partition_the_section_with_nc_gaps() {
        let section = section();
        let (chords, omissions) = harmony(
            &[
                harmony_event("C", &["C", "E", "G"], "C", "C", 0, 960),
                harmony_event("G", &["G", "B", "D"], "G", "G", 1920, 2880),
            ],
            &section,
            480,
        );
        assert_eq!(chords.unwrap(), ["1:maj:8 NC:8", "5:maj:8 NC:8"]);
        assert!(omissions.is_empty());

        let (chords, omissions) = harmony(
            &[
                harmony_event("C", &["C", "E", "G"], "C", "C", 0, 1920),
                harmony_event("G", &["G", "B", "D"], "G", "G", 960, 3840),
            ],
            &section,
            480,
        );
        assert_eq!(chords.unwrap(), ["1:maj:16", "NC:16"]);
        assert_eq!(omissions.len(), 1);
        assert!(omissions[0].message.contains("overlaps"));
    }

    #[test]
    fn slash_basses_do_not_change_the_chord_quality() {
        let harmony = HarmonyChord::from_explicit(
            ["D", "C", "E", "G"].into_iter().map(note_name).collect(),
            Some(note_name("C")),
            Some(note_name("D")),
            Some("C/D".into()),
        )
        .unwrap();
        let event = HarmonyEvent {
            id: "harmony".into(),
            start_tick: TimelineTick(0),
            end_tick: TimelineTick(3840),
            chord: harmony,
        };
        assert_eq!(chord(&section(), &event), Some("1:maj/2".into()));
    }

    #[test]
    fn automation_elements_split_at_four_bars_and_assert_inner_bar_lines() {
        let mut long = section();
        long.end_tick = 15_360;
        long.bar_lengths = vec![1_920; 8];
        long.bar_starts = (0..8).map(|bar| bar * 1_920).collect();
        let motions = [
            ControlMotion {
                tick: 0,
                order: 0,
                target: AutomationTarget::Point(PointKind::ModWheel),
                from: 0.0833,
                to: None,
                duration: 0,
            },
            ControlMotion {
                tick: 1_920,
                order: 1,
                target: AutomationTarget::Point(PointKind::ModWheel),
                from: 0.1,
                to: Some(0.7),
                duration: 1_920,
            },
        ];
        let motions = motions.iter().collect::<Vec<_>>();
        let value = automation_value(&long, 480, &motions);
        assert_eq!(
            value,
            json!([
                "0.0833:16 || 0.1->0.7:16 || -:16 || -:16",
                "-:16 || -:16 || -:16 || -:16"
            ])
        );
    }

    #[test]
    fn long_automation_runs_keep_their_exact_compression() {
        let section = section();
        let values = (0..2000)
            .map(|index| {
                (
                    index as u64 * 15,
                    index as u32,
                    Point::value(
                        PointKind::ModWheel,
                        f32::from(u8::try_from(index % 2).unwrap()),
                    ),
                )
            })
            .collect::<Vec<_>>();
        let events = coalesce(&values, 960, &[]);
        assert_eq!(events.len(), 1000);
        assert!(events.iter().all(|event| event.to.is_some()));

        let linear = (0..4000)
            .map(|index| {
                (
                    index as u64 * 15,
                    index as u32,
                    Point::value(
                        PointKind::ModWheel,
                        ramp_value(0, 3999 * 15, index as u64 * 15, 0.0, 1.0),
                    ),
                )
            })
            .collect::<Vec<_>>();
        let events = coalesce(&linear, 960, &[]);
        assert_eq!(events.len(), 1);
        assert_eq!(
            control_event(&section, 960, "lead", &events[0])["kind"],
            "automation"
        );

        let mut broken = (0..500)
            .map(|index| {
                (
                    index as u64 * 15,
                    index as u32,
                    Point::value(
                        PointKind::ModWheel,
                        ramp_value(0, 499 * 15, index as u64 * 15, 0.0, 1.0),
                    ),
                )
            })
            .collect::<Vec<_>>();
        broken.push((500 * 15, 500, Point::value(PointKind::ModWheel, 0.75)));
        let events = coalesce(&broken, 960, &[]);
        assert_eq!(events.len(), 2);
        let event = control_event(&section, 960, "lead", &events[0]);
        assert_eq!(event["kind"], "automation");
        assert_eq!(event["duration_quarters"], rational(499 * 15, 960));
        assert_eq!(
            control_event(&section, 960, "lead", &events[1])["kind"],
            "mod_wheel"
        );
    }
}
