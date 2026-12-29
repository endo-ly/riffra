//! Parameter values and curves over the sections of a song.

use std::collections::BTreeMap;

use num_rational::BigRational;
use serde_json::{Map, Value};

use super::mix::{EffectRef, Owner, check_effect, check_owner, occurrence_numbers};
use super::{Bar, KitSpec, ParameterValue, Position};
use crate::score::{
    Error, Occurrence, Result, ScorePlan, fields, number, object, q, string, time, validate_gain_db,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AutomationTarget {
    Track {
        owner: Owner,
        parameter: String,
    },
    Bus {
        id: String,
        parameter: String,
    },
    Master,
    Send {
        track: String,
        bus: String,
    },
    Sidechain {
        from: String,
        to: EffectRef,
    },
    Effect {
        effect: EffectRef,
        parameter: String,
    },
    Source {
        instrument: String,
        parameter: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Interpolation {
    Linear,
    Step,
}

/// One target's curves as written.
pub(in crate::score) struct AutomationDeclaration {
    target: AutomationTarget,
    path: String,
    sections: BTreeMap<String, SectionCurves>,
}

/// The curves of one section: one for every occurrence and its exceptions.
#[derive(Default)]
struct SectionCurves {
    every: Option<Vec<CurvePoint>>,
    occurrences: BTreeMap<usize, Vec<CurvePoint>>,
}

struct CurvePoint {
    at: Position,
    value: ParameterValue,
    ramp: bool,
    source: PointSource,
}

/// The Score text that wrote a point.
#[derive(Debug, Clone)]
pub(crate) struct PointSource {
    pub(super) path: String,
    /// The offset and text of the token inside the scalar at `path`; `None`
    /// when the whole scalar is the value.
    token: Option<(usize, String)>,
}

impl PointSource {
    /// A point written as the whole value of the field at `path`.
    pub(super) fn field(path: String) -> Self {
        Self { path, token: None }
    }

    pub(in crate::score) fn error(&self, message: impl Into<String>) -> Error {
        let error = Error::new(&self.path, message);
        match &self.token {
            Some((offset, token)) => error.with_token_location(&self.path, *offset, token),
            None => error,
        }
    }
}

/// One target's points on the song timeline.
#[derive(Debug, Clone)]
pub(crate) struct AutomationLane {
    pub(crate) target: AutomationTarget,
    pub(crate) path: String,
    pub(crate) points: Vec<LanePoint>,
}

#[derive(Debug, Clone)]
pub(crate) struct LanePoint {
    pub(crate) tick: u64,
    pub(crate) value: ParameterValue,
    /// Whether the value moves in a straight line from the previous point.
    pub(crate) ramp: bool,
    pub(crate) source: PointSource,
}

impl AutomationLane {
    pub(crate) fn interpolation(&self) -> Interpolation {
        if self.points.iter().any(|point| point.ramp) {
            Interpolation::Linear
        } else {
            Interpolation::Step
        }
    }
}

impl AutomationDeclaration {
    /// The offset of every written point inside its bar.
    pub(in crate::score) fn offsets(&self) -> impl Iterator<Item = &BigRational> {
        self.sections
            .values()
            .flat_map(|section| section.every.iter().chain(section.occurrences.values()))
            .flatten()
            .map(|point| &point.at.offset)
    }
}

pub(super) fn parse(
    value: &Value,
    kits: &BTreeMap<String, KitSpec>,
) -> Result<Vec<AutomationDeclaration>> {
    fields(value, &["tracks", "buses", "master"], "mix.automation")?;
    let mut declarations = Vec::new();
    for (group, value) in entries(value, "mix.automation")? {
        let path = format!("mix.automation.{group}");
        if group == "master" {
            declare(&Owner::Master, value, &path, &mut declarations)?;
            continue;
        }
        for (id, value) in entries(value, &path)? {
            let owner = if group == "buses" {
                Owner::Bus(id.clone())
            } else if kits.contains_key(id) {
                Owner::Kit(id.clone())
            } else {
                Owner::Instrument(id.clone())
            };
            declare(&owner, value, &format!("{path}.{id}"), &mut declarations)?;
        }
    }
    Ok(declarations)
}

fn entries<'a>(value: &'a Value, path: &str) -> Result<&'a Map<String, Value>> {
    let map = object(value, path)?;
    if map.is_empty() {
        return Err(Error::new(path, "mapping must not be empty"));
    }
    Ok(map)
}

fn declare(
    owner: &Owner,
    value: &Value,
    path: &str,
    declarations: &mut Vec<AutomationDeclaration>,
) -> Result<()> {
    for (key, value) in entries(value, path)? {
        let path = format!("{path}.{key}");
        let target = target(owner, key, &path)?;
        let sections = sections(&target, value, &path)?;
        declarations.push(AutomationDeclaration {
            target,
            path,
            sections,
        });
    }
    Ok(())
}

/// Reads what the key of one `owner` moves.
fn target(owner: &Owner, key: &str, path: &str) -> Result<AutomationTarget> {
    let unavailable = || Err(Error::new(path, format!("{key} is not available here")));
    let id = |text: &str| {
        if text.is_empty() {
            return Err(Error::new(
                path,
                format!("incomplete automation target {key}"),
            ));
        }
        Ok(text.to_owned())
    };
    if let Some(bus) = key.strip_prefix("send:") {
        let (Owner::Instrument(track) | Owner::Kit(track)) = owner else {
            return unavailable();
        };
        return Ok(AutomationTarget::Send {
            track: track.clone(),
            bus: id(bus)?,
        });
    }
    if let Some(parameter) = key.strip_prefix("source:") {
        let Owner::Instrument(instrument) = owner else {
            return unavailable();
        };
        return Ok(AutomationTarget::Source {
            instrument: instrument.clone(),
            parameter: id(parameter)?,
        });
    }
    if let Some(route) = key.strip_prefix("sidechain:") {
        let (effect, from) = route.split_once(':').unwrap_or((route, ""));
        return Ok(AutomationTarget::Sidechain {
            from: id(from)?,
            to: EffectRef {
                owner: owner.clone(),
                id: id(effect)?,
            },
        });
    }
    if ["volume", "gain", "pan"].contains(&key) {
        return match (key, owner) {
            ("volume" | "pan", Owner::Instrument(_) | Owner::Kit(_)) => {
                Ok(AutomationTarget::Track {
                    owner: owner.clone(),
                    parameter: key.to_owned(),
                })
            }
            ("gain" | "pan", Owner::Bus(id)) => Ok(AutomationTarget::Bus {
                id: id.clone(),
                parameter: key.to_owned(),
            }),
            ("gain", Owner::Master) => Ok(AutomationTarget::Master),
            _ => unavailable(),
        };
    }
    let Some((effect, parameter)) = key.split_once('.') else {
        return Err(Error::new(path, format!("unknown automation target {key}")));
    };
    Ok(AutomationTarget::Effect {
        effect: EffectRef {
            owner: owner.clone(),
            id: id(effect)?,
        },
        parameter: id(parameter)?,
    })
}

fn sections(
    target: &AutomationTarget,
    value: &Value,
    path: &str,
) -> Result<BTreeMap<String, SectionCurves>> {
    let mut sections = BTreeMap::<String, SectionCurves>::new();
    for (key, value) in entries(value, path)? {
        let path = format!("{path}.{key}");
        let points = curve(value, &path)?;
        for point in &points {
            check_value(target, point)?;
        }
        if let Some((name, number)) = key.split_once('#') {
            let number = positive(number)
                .filter(|_| !number.starts_with('0'))
                .ok_or_else(|| Error::new(&path, "expected section#occurrence"))?;
            sections
                .entry(name.to_owned())
                .or_default()
                .occurrences
                .insert(number, points);
        } else {
            sections.entry(key.clone()).or_default().every = Some(points);
        }
    }
    Ok(sections)
}

/// Reads the points of one section, in the order they are written.
fn curve(value: &Value, path: &str) -> Result<Vec<CurvePoint>> {
    match value {
        Value::String(text) => curve_text(text, path),
        Value::Array(items) => {
            let mut points = Vec::new();
            for (index, item) in items.iter().enumerate() {
                let path = format!("{path}[{index}]");
                points.extend(curve_text(string(item, &path)?, &path)?);
            }
            if points.is_empty() {
                return Err(Error::new(path, "curve must contain a point"));
            }
            Ok(points)
        }
        _ => Ok(vec![CurvePoint {
            at: Position {
                bar: Bar::Number(1),
                offset: q(0, 1),
            },
            value: match value {
                Value::Bool(flag) => ParameterValue::Bool(*flag),
                Value::Number(_) => ParameterValue::Number(number(value, path)?),
                _ => return Err(Error::new(path, "expected a number, a boolean, or a curve")),
            },
            ramp: false,
            source: PointSource::field(path.to_owned()),
        }]),
    }
}

fn curve_text(text: &str, path: &str) -> Result<Vec<CurvePoint>> {
    let mut points = Vec::new();
    let mut start = None;
    let mut quoted = false;
    for (index, character) in text.char_indices().chain([(text.len(), ' ')]) {
        if character == '"' {
            quoted = !quoted;
        }
        let separates = character.is_whitespace() && (!quoted || index == text.len());
        match start {
            None if !separates => start = Some(index),
            Some(from) if separates => {
                points.push(curve_point(
                    &text[from..index],
                    PointSource {
                        path: path.to_owned(),
                        token: Some((from, text[from..index].to_owned())),
                    },
                )?);
                start = None;
            }
            _ => {}
        }
    }
    if points.is_empty() {
        return Err(Error::new(path, "curve must contain a point"));
    }
    Ok(points)
}

fn curve_point(token: &str, source: PointSource) -> Result<CurvePoint> {
    let (ramp, body) = token
        .strip_prefix("->")
        .map_or((false, token), |body| (true, body));
    let (at, value) = body
        .split_once('=')
        .ok_or_else(|| source.error("expected position=value"))?;
    let at = curve_position(at)
        .ok_or_else(|| source.error("expected a position such as 9, 4.10, 4+1/3, or last.13"))?;
    let value = match value {
        "true" => Some(ParameterValue::Bool(true)),
        "false" => Some(ParameterValue::Bool(false)),
        _ => match value.strip_prefix('"') {
            Some(text) => text
                .strip_suffix('"')
                .filter(|text| !text.is_empty() && !text.contains('"'))
                .map(|text| ParameterValue::Text(text.to_owned())),
            None => serde_json::from_str::<serde_json::Number>(value)
                .ok()
                .and_then(|number| number.as_f64())
                .map(ParameterValue::Number),
        },
    }
    .ok_or_else(|| source.error("expected a number, true, false, or quoted text"))?;
    Ok(CurvePoint {
        at,
        value,
        ramp,
        source,
    })
}

fn curve_position(text: &str) -> Option<Position> {
    let (bar, offset) = text.split_at(text.find(['.', '+']).unwrap_or(text.len()));
    let bar = if bar == "last" {
        Bar::Last
    } else {
        Bar::Number(positive(bar)?)
    };
    let offset = if let Some(step) = offset.strip_prefix('.') {
        q(i64::try_from(positive(step)?).ok()? - 1, 4)
    } else if let Some(quarters) = offset.strip_prefix('+') {
        let written = quarters
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'.' | b'/'))
            && quarters.matches('.').count() <= 1;
        time::rational(&Value::String(quarters.to_owned()), "")
            .ok()
            .filter(|_| written)?
    } else {
        q(0, 1)
    };
    Some(Position { bar, offset })
}

fn positive(text: &str) -> Option<usize> {
    text.bytes()
        .all(|byte| byte.is_ascii_digit())
        .then(|| text.parse().ok())
        .flatten()
        .filter(|number| *number > 0)
}

/// Checks a value against its target. Device parameters are checked once the
/// device that defines them is known.
fn check_value(target: &AutomationTarget, point: &CurvePoint) -> Result<()> {
    let device = matches!(
        target,
        AutomationTarget::Effect { .. } | AutomationTarget::Source { .. }
    );
    if device {
        return Ok(());
    }
    let ParameterValue::Number(value) = point.value else {
        return Err(point.source.error("expected a number"));
    };
    let range = match target {
        AutomationTarget::Track { parameter, .. } | AutomationTarget::Bus { parameter, .. }
            if parameter == "pan" =>
        {
            -1.0..=1.0
        }
        AutomationTarget::Track { .. } => {
            return validate_gain_db(value, "")
                .map(|_| ())
                .map_err(|error| point.source.error(error.message));
        }
        AutomationTarget::Master => -90.0..=0.0,
        _ => -90.0..=24.0,
    };
    if !range.contains(&value) {
        return Err(point.source.error(format!(
            "expected a number in {}..{}",
            range.start(),
            range.end()
        )));
    }
    Ok(())
}

/// Places every declared curve on the timeline of a compiled Score.
///
/// # Errors
/// Returns an error for undefined targets, sections, and occurrences, and for
/// points that are out of order or outside their bar.
pub(in crate::score) fn lanes(
    plan: &ScorePlan,
    declarations: Vec<AutomationDeclaration>,
) -> Result<Vec<AutomationLane>> {
    declarations
        .into_iter()
        .map(|declaration| {
            check_target(plan, &declaration)?;
            check_sections(plan, &declaration)?;
            Ok(AutomationLane {
                points: lane_points(plan, &declaration.sections)?,
                target: declaration.target,
                path: declaration.path,
            })
        })
        .collect()
}

fn check_target(plan: &ScorePlan, declaration: &AutomationDeclaration) -> Result<()> {
    let path = &declaration.path;
    let mix = plan
        .mix
        .as_ref()
        .expect("automation is declared in the mix");
    let (exists, message) = match &declaration.target {
        AutomationTarget::Track { owner, .. } => return check_owner(plan, mix, owner, path),
        AutomationTarget::Effect { effect, .. } => return check_effect(plan, mix, effect, path),
        AutomationTarget::Bus { id, .. } => (mix.buses.contains_key(id), "undefined bus"),
        AutomationTarget::Master => return Ok(()),
        AutomationTarget::Send { track, bus } => (
            mix.tracks
                .get(track)
                .is_some_and(|track| track.sends.contains_key(bus)),
            "undefined send",
        ),
        AutomationTarget::Sidechain { from, to } => (
            mix.sidechain
                .iter()
                .any(|route| route.from == *from && route.to == *to),
            "undefined sidechain route",
        ),
        AutomationTarget::Source { instrument, .. } => (
            plan.production_sources.contains_key(instrument),
            "source parameters require a VST3 instrument",
        ),
    };
    if !exists {
        return Err(Error::new(path, message));
    }
    Ok(())
}

fn check_sections(plan: &ScorePlan, declaration: &AutomationDeclaration) -> Result<()> {
    for (name, curves) in &declaration.sections {
        let path = format!("{}.{name}", declaration.path);
        let count = plan
            .sections
            .iter()
            .filter(|occurrence| occurrence.section == *name)
            .count();
        if let Some((number, _)) = curves.occurrences.last_key_value()
            && *number > count
        {
            return Err(Error::new(
                format!("{path}#{number}"),
                format!("{name} occurs {count} times in form"),
            ));
        }
        if count == 0 {
            return Err(Error::new(path, "section does not occur in form"));
        }
    }
    Ok(())
}

fn lane_points(
    plan: &ScorePlan,
    sections: &BTreeMap<String, SectionCurves>,
) -> Result<Vec<LanePoint>> {
    let mut points = Vec::<LanePoint>::new();
    for (occurrence, number) in plan.sections.iter().zip(occurrence_numbers(plan)) {
        let Some(curves) = sections.get(&occurrence.section) else {
            continue;
        };
        let curve = curves.occurrences.get(&number).or(curves.every.as_ref());
        for point in curve.into_iter().flatten() {
            let tick = point_tick(point, occurrence, plan.ticks_per_beat)?;
            let previous = points.last();
            if previous.is_some_and(|previous| tick <= previous.tick) {
                return Err(point.source.error("points must follow each other in time"));
            }
            if point.ramp && previous.is_none() {
                return Err(point.source.error("-> requires an earlier point"));
            }
            points.push(LanePoint {
                tick,
                value: point.value.clone(),
                ramp: point.ramp,
                source: point.source.clone(),
            });
        }
    }
    if points.iter().any(|point| point.ramp) {
        points = hold_until_switches(points);
    }
    Ok(points)
}

fn point_tick(point: &CurvePoint, occurrence: &Occurrence, ticks_per_beat: u16) -> Result<u64> {
    let bar = match point.at.bar {
        Bar::Number(bar) => bar,
        Bar::Last => occurrence.bars,
    };
    if bar > occurrence.bars {
        return Err(point.source.error("bar is outside the section"));
    }
    let start = occurrence.bar_start_ticks[bar - 1];
    time::tick(&point.at.offset, ticks_per_beat)
        .ok()
        .filter(|offset| *offset < occurrence.bar_end_ticks[bar - 1] - start)
        .map(|offset| start + offset)
        .ok_or_else(|| point.source.error("position is outside the bar"))
}

/// Keeps each value up to the tick before the point that switches it, on a lane
/// that otherwise moves in straight lines.
fn hold_until_switches(points: Vec<LanePoint>) -> Vec<LanePoint> {
    let mut held = Vec::<LanePoint>::with_capacity(points.len());
    for point in points {
        if let Some(previous) = held.last()
            && !point.ramp
            && point.value != previous.value
            && previous.tick + 1 < point.tick
        {
            held.push(LanePoint {
                tick: point.tick - 1,
                ramp: false,
                ..previous.clone()
            });
        }
        held.push(point);
    }
    held
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::score::compile;

    /// Two choruses around a one-bar verse whose last bar is short.
    fn score(automation: &Value) -> String {
        json!({
            "meta": {"title": "Automation", "bpm": 120, "meter": "4/4"},
            "form": [
                {"section": "chorus", "bars": 2, "tonic": "C"},
                {"section": "verse", "bars": 1, "tonic": "C", "last_bar_quarters": 2},
                {"section": "chorus", "bars": 2, "tonic": "C"}
            ],
            "sections": {"chorus": {}, "verse": {}},
            "instruments": {
                "synth": {
                    "source": {"vst3": {"plugin": "Synth"}},
                    "effects": [
                        {"id": "eq", "vst3": {"plugin": "EQ"}},
                        {"id": "comp", "vst3": {"plugin": "Comp"}}
                    ]
                },
                "kick": {"kit": "drums", "trigger_note_midi": 36}
            },
            "kits": {"drums": {"source": {"vst3": {"plugin": "Drums"}}}},
            "mix": {
                "tracks": {"synth": {"sends": {"room": -12}}},
                "buses": {"room": {"kind": "return"}},
                "sidechain": [{"from": "drums", "to": {"instrument": "synth", "effect": "comp"}}],
                "automation": automation
            }
        })
        .to_string()
    }

    fn volume(sections: &Value) -> String {
        score(&json!({"tracks": {"synth": {"volume": sections}}}))
    }

    /// The points of the synth volume as (quarters, extra ticks, value).
    fn points(sections: &Value) -> (Interpolation, Vec<(u64, i64, f64)>) {
        let plan = compile(&volume(sections)).unwrap();
        let ppq = u64::from(plan.ticks_per_beat);
        let lane = &plan.automation[0];
        let points = lane
            .points
            .iter()
            .map(|point| {
                let ParameterValue::Number(value) = point.value else {
                    panic!("volume is a number");
                };
                let quarter = (point.tick + 1) / ppq;
                let extra =
                    i64::try_from(point.tick).unwrap() - i64::try_from(quarter * ppq).unwrap();
                (quarter, extra, value)
            })
            .collect();
        (lane.interpolation(), points)
    }

    #[test]
    fn keys_select_their_target() {
        let synth = || Owner::Instrument("synth".into());
        let effect = |id: &str, parameter: &str| AutomationTarget::Effect {
            effect: EffectRef {
                owner: synth(),
                id: id.into(),
            },
            parameter: parameter.into(),
        };
        for (key, expected) in [
            (
                "pan",
                AutomationTarget::Track {
                    owner: synth(),
                    parameter: "pan".into(),
                },
            ),
            (
                "send:room",
                AutomationTarget::Send {
                    track: "synth".into(),
                    bus: "room".into(),
                },
            ),
            (
                "source:Filter 1.Cutoff#3",
                AutomationTarget::Source {
                    instrument: "synth".into(),
                    parameter: "Filter 1.Cutoff#3".into(),
                },
            ),
            (
                "sidechain:comp:kit:drums",
                AutomationTarget::Sidechain {
                    from: "kit:drums".into(),
                    to: EffectRef {
                        owner: synth(),
                        id: "comp".into(),
                    },
                },
            ),
            (
                "eq.Threshold (dB) 1.5: x",
                effect("eq", "Threshold (dB) 1.5: x"),
            ),
            ("volume.gain", effect("volume", "gain")),
        ] {
            assert_eq!(target(&synth(), key, "path").unwrap(), expected, "{key}");
        }
        assert_eq!(
            target(&Owner::Master, "sidechain:glue:drums", "path").unwrap(),
            AutomationTarget::Sidechain {
                from: "drums".into(),
                to: EffectRef {
                    owner: Owner::Master,
                    id: "glue".into(),
                },
            }
        );
        for (owner, key) in [
            (synth(), "gain"),
            (synth(), "cutoff"),
            (synth(), "eq."),
            (synth(), "send:"),
            (synth(), "sidechain:comp"),
            (Owner::Kit("drums".into()), "source:Cutoff"),
            (Owner::Bus("room".into()), "volume"),
            (Owner::Bus("room".into()), "send:room"),
            (Owner::Master, "pan"),
        ] {
            assert!(target(&owner, key, "path").is_err(), "{owner:?} {key}");
        }
    }

    #[test]
    fn numbered_occurrences_replace_the_shared_curve() {
        assert_eq!(
            points(&json!({"chorus": "1=0 2.5=1", "chorus#2": -3})),
            (
                Interpolation::Step,
                vec![(0, 0, 0.0), (5, 0, 1.0), (10, 0, -3.0)]
            )
        );
        assert_eq!(
            points(&json!({"chorus#1": ["1=0", "last.5=1"], "verse": -1})),
            (
                Interpolation::Step,
                vec![(0, 0, 0.0), (5, 0, 1.0), (8, 0, -1.0)]
            )
        );
    }

    #[test]
    fn lines_start_at_the_previous_point_and_switches_hold_until_they_apply() {
        assert_eq!(
            points(&json!({"chorus": "1=0 ->1+1=4 2=4 2.5=1", "verse": "->1+3/2=-2"})),
            (
                Interpolation::Linear,
                vec![
                    (0, 0, 0.0),
                    (1, 0, 4.0),
                    (4, 0, 4.0),
                    (5, -1, 4.0),
                    (5, 0, 1.0),
                    (9, 240, -2.0),
                    (10, -1, -2.0),
                    (10, 0, 0.0),
                    (11, 0, 4.0),
                    (14, 0, 4.0),
                    (15, -1, 4.0),
                    (15, 0, 1.0),
                ]
            )
        );
        // A switch one tick after the previous point has no room to hold it.
        assert_eq!(
            points(&json!({"verse": "1=0 ->1+479/480=1 1+1=2"})).1,
            [(8, 0, 0.0), (9, -1, 1.0), (9, 0, 2.0)]
        );
    }

    #[test]
    fn invalid_curves_report_their_token() {
        for (sections, key, token) in [
            (json!({"chorus": "->1=0"}), "chorus", "->1=0"),
            (json!({"chorus": "2=0 1=1"}), "chorus", "1=1"),
            (json!({"chorus": "last=0 2=1"}), "chorus", "2=1"),
            (json!({"chorus": ["1=0", "1.1=1"]}), "chorus[1]", "1.1=1"),
            (json!({"chorus": "3=0"}), "chorus", "3=0"),
            (json!({"verse": "1.9=0"}), "verse", "1.9=0"),
            (json!({"chorus": "1=0 1.0=1"}), "chorus", "1.0=1"),
            (json!({"chorus": "1+-1=0"}), "chorus", "1+-1=0"),
            (json!({"chorus": "1=0 ->"}), "chorus", "->"),
            (json!({"chorus": "1=\"a b\" 2=1"}), "chorus", "1=\"a b\""),
            (json!({"chorus": "1=\"a b"}), "chorus", "1=\"a b"),
        ] {
            let error = compile(&volume(&sections)).unwrap_err();
            assert_eq!(
                error.path,
                format!("mix.automation.tracks.synth.volume.{key}"),
                "{sections}"
            );
            assert_eq!(error.detail["actual"], token);
        }
        for (sections, key) in [
            (json!({"chorus": ""}), ".chorus"),
            (json!({"chorus": []}), ".chorus"),
            (json!({"chorus": null}), ".chorus"),
            (json!({"bridge": 0}), ".bridge"),
            (json!({"chorus#3": 0}), ".chorus#3"),
            (json!({"chorus#0": 0}), ".chorus#0"),
            (json!({}), ""),
        ] {
            assert_eq!(
                compile(&volume(&sections)).unwrap_err().path,
                format!("mix.automation.tracks.synth.volume{key}"),
                "{sections}"
            );
        }

        let curve =
            compile(&volume(&json!({"chorus": "CURVE"})).replace("\"CURVE\"", "'1=0\n  2=0 9=1'"))
                .unwrap_err();
        assert_eq!((curve.line, curve.column), (2, 7));
    }

    #[test]
    fn targets_must_exist_in_the_score() {
        for (path, automation) in [
            (
                "tracks.kick.volume",
                json!({"tracks": {"kick": {"volume": {"verse": 0}}}}),
            ),
            (
                "buses.hall.gain",
                json!({"buses": {"hall": {"gain": {"verse": 0}}}}),
            ),
            (
                "tracks.synth.send:hall",
                json!({"tracks": {"synth": {"send:hall": {"verse": 0}}}}),
            ),
            (
                "tracks.synth.sidechain:eq:drums",
                json!({"tracks": {"synth": {"sidechain:eq:drums": {"verse": 0}}}}),
            ),
            (
                "tracks.synth.delay.mix",
                json!({"tracks": {"synth": {"delay.mix": {"verse": 0}}}}),
            ),
            (
                "tracks.kick.source:Cutoff",
                json!({"tracks": {"kick": {"source:Cutoff": {"verse": 0}}}}),
            ),
            ("master", json!({"master": {}})),
        ] {
            assert_eq!(
                compile(&score(&automation)).unwrap_err().path,
                format!("mix.automation.{path}")
            );
        }
    }
}
