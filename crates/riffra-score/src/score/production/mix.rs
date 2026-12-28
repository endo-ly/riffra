use std::collections::{BTreeMap, BTreeSet};

use num_bigint::BigInt;
use num_rational::BigRational;
use serde_json::Value;

use super::automation::{
    self, AutomationDeclaration, AutomationLane, AutomationTarget, LanePoint, PointSource,
};
use super::{EffectSpec, KitSpec, ParameterValue, optional_string, parse_effects};
use crate::score::{
    Error, MusicalEvent, Result, ScorePlan, array, fields, integer, number, object,
    optional_number, required, string, time,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BusKind {
    Group,
    Return,
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum SendPosition {
    Pre,
    Post,
}

#[derive(Debug, Clone)]
pub(crate) struct SendSpec {
    pub level_db: f64,
    pub(crate) position: SendPosition,
    pub(crate) enabled: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct TrackMix {
    pub(crate) gain_db: Option<f64>,
    pub(crate) pan: Option<f64>,
    pub(crate) output: Option<String>,
    pub(crate) sends: BTreeMap<String, SendSpec>,
}

#[derive(Debug, Clone)]
pub(crate) struct Bus {
    pub(crate) kind: BusKind,
    pub gain_db: f64,
    pub(crate) pan: f64,
    pub(crate) effects: Vec<EffectSpec>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Owner {
    Instrument(String),
    Kit(String),
    Bus(String),
    Master,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct EffectRef {
    pub(crate) owner: Owner,
    pub(crate) id: String,
}

#[derive(Debug, Clone)]
pub(crate) struct Sidechain {
    pub(crate) from: String,
    pub(crate) to: EffectRef,
    pub send: SendSpec,
}

/// A Track volume dip at every note of a trigger instrument, recovering linearly.
#[derive(Debug, Clone)]
pub(in crate::score) struct Ducking {
    from: String,
    to: String,
    section: Option<String>,
    occurrence: Option<usize>,
    depth_db: f64,
    pub(in crate::score) release_quarters: BigRational,
}

#[derive(Debug, Clone, Default)]
pub struct Mix {
    pub(crate) tracks: BTreeMap<String, TrackMix>,
    pub(crate) buses: BTreeMap<String, Bus>,
    pub(crate) sidechain: Vec<Sidechain>,
    pub(in crate::score) ducking: Vec<Ducking>,
    pub(crate) master_gain_db: f64,
    pub(crate) master_effects: Vec<EffectSpec>,
}

fn text(value: &Value, key: &str, path: &str) -> Result<String> {
    optional_string(value, key, path)?
        .ok_or_else(|| Error::new(format!("{path}.{key}"), "required field is missing"))
}

fn gain(value: f64, path: &str) -> Result<f64> {
    super::super::validate_gain_db(value, path)
}

fn pan(value: f64, path: &str) -> Result<f64> {
    if !(-1.0..=1.0).contains(&value) {
        return Err(Error::new(path, "expected pan -1..1"));
    }
    Ok(value)
}

fn send(value: &Value, path: &str, scalar: bool) -> Result<SendSpec> {
    if scalar && value.is_number() {
        return Ok(SendSpec {
            level_db: gain(number(value, path)?, path)?,
            position: SendPosition::Post,
            enabled: true,
        });
    }
    if scalar {
        fields(value, &["level_db", "position", "enabled"], path)?;
    }
    let level_db = gain(
        optional_number(value, "level_db", 0.0, path)?,
        &format!("{path}.level_db"),
    )?;
    let position = match value
        .get("position")
        .map(|v| string(v, &format!("{path}.position")))
        .transpose()?
    {
        None | Some("post") => SendPosition::Post,
        Some("pre") => SendPosition::Pre,
        Some(_) => {
            return Err(Error::new(
                format!("{path}.position"),
                "expected pre or post",
            ));
        }
    };
    let enabled = value
        .get("enabled")
        .map(|v| {
            v.as_bool()
                .ok_or_else(|| Error::new(format!("{path}.enabled"), "expected a boolean"))
        })
        .transpose()?
        .unwrap_or(true);
    Ok(SendSpec {
        level_db,
        position,
        enabled,
    })
}

fn effects(value: &Value, path: &str) -> Result<Vec<EffectSpec>> {
    value
        .get("effects")
        .map(|v| parse_effects(v, &format!("{path}.effects")))
        .transpose()
        .map(Option::unwrap_or_default)
}

fn owner(value: &Value, path: &str, id_key: &str) -> Result<EffectRef> {
    fields(value, &["instrument", "kit", "bus", "master", id_key], path)?;
    let mut selected = Vec::new();
    for key in ["instrument", "kit", "bus"] {
        if let Some(id) = optional_string(value, key, path)? {
            selected.push(match key {
                "instrument" => Owner::Instrument(id),
                "kit" => Owner::Kit(id),
                _ => Owner::Bus(id),
            });
        }
    }
    if let Some(master) = value.get("master") {
        if master != &Value::Bool(true) {
            return Err(Error::new(format!("{path}.master"), "master must be true"));
        }
        selected.push(Owner::Master);
    }
    if selected.len() != 1 {
        return Err(Error::new(path, "expected exactly one effect owner"));
    }
    Ok(EffectRef {
        owner: selected.remove(0),
        id: text(value, id_key, path)?,
    })
}

/// Parses `mix` and, separately, the automation it declares.
pub(in crate::score) fn parse(
    value: &Value,
    kits: &BTreeMap<String, KitSpec>,
) -> Result<(Mix, Vec<AutomationDeclaration>)> {
    fields(
        value,
        &[
            "tracks",
            "buses",
            "sidechain",
            "automation",
            "ducking",
            "master",
        ],
        "mix",
    )?;
    let mut buses = BTreeMap::new();
    if let Some(values) = value.get("buses") {
        for (id, value) in object(values, "mix.buses")? {
            let path = format!("mix.buses.{id}");
            if id.is_empty() || id == "master" {
                return Err(Error::new(
                    &path,
                    "bus id must be nonempty and cannot be master",
                ));
            }
            fields(value, &["kind", "gain_db", "pan", "effects"], &path)?;
            let kind = match text(value, "kind", &path)?.as_str() {
                "group" => BusKind::Group,
                "return" => BusKind::Return,
                _ => {
                    return Err(Error::new(
                        format!("{path}.kind"),
                        "expected group or return",
                    ));
                }
            };
            buses.insert(
                id.clone(),
                Bus {
                    kind,
                    gain_db: gain(
                        optional_number(value, "gain_db", 0.0, &path)?,
                        &format!("{path}.gain_db"),
                    )?,
                    pan: pan(
                        optional_number(value, "pan", 0.0, &path)?,
                        &format!("{path}.pan"),
                    )?,
                    effects: effects(value, &path)?,
                },
            );
        }
    }
    let mut tracks = BTreeMap::new();
    if let Some(values) = value.get("tracks") {
        for (id, value) in object(values, "mix.tracks")? {
            let path = format!("mix.tracks.{id}");
            fields(value, &["gain_db", "pan", "output", "sends"], &path)?;
            let gain_db = value
                .get("gain_db")
                .map(|v| {
                    gain(
                        number(v, &format!("{path}.gain_db"))?,
                        &format!("{path}.gain_db"),
                    )
                })
                .transpose()?;
            let pan = value
                .get("pan")
                .map(|v| pan(number(v, &format!("{path}.pan"))?, &format!("{path}.pan")))
                .transpose()?;
            let output = optional_string(value, "output", &path)?;
            let mut sends = BTreeMap::new();
            if let Some(values) = value.get("sends") {
                for (bus, value) in object(values, &format!("{path}.sends"))? {
                    sends.insert(
                        bus.clone(),
                        send(value, &format!("{path}.sends.{bus}"), true)?,
                    );
                }
            }
            tracks.insert(
                id.clone(),
                TrackMix {
                    gain_db,
                    pan,
                    output,
                    sends,
                },
            );
        }
    }
    let mut sidechain = Vec::new();
    if let Some(values) = value.get("sidechain") {
        for (index, value) in array(values, "mix.sidechain")?.iter().enumerate() {
            let path = format!("mix.sidechain[{index}]");
            fields(
                value,
                &["from", "to", "level_db", "position", "enabled"],
                &path,
            )?;
            sidechain.push(Sidechain {
                from: text(value, "from", &path)?,
                to: owner(
                    required(value, "to", &path)?,
                    &format!("{path}.to"),
                    "effect",
                )?,
                send: send(value, &path, false)?,
            });
        }
    }
    let (master_gain_db, master_effects) = if let Some(master) = value.get("master") {
        fields(master, &["gain_db", "effects"], "mix.master")?;
        (
            gain(
                optional_number(master, "gain_db", 0.0, "mix.master")?,
                "mix.master.gain_db",
            )?,
            effects(master, "mix.master")?,
        )
    } else {
        (0.0, Vec::new())
    };
    let automation = value
        .get("automation")
        .map(|value| automation::parse(value, kits))
        .transpose()?
        .unwrap_or_default();
    let ducking = value
        .get("ducking")
        .map(parse_ducking)
        .transpose()?
        .unwrap_or_default();
    let mix = Mix {
        tracks,
        buses,
        sidechain,
        ducking,
        master_gain_db,
        master_effects,
    };
    Ok((mix, automation))
}

fn occurrence(value: &Value, path: &str) -> Result<Option<usize>> {
    value
        .get("occurrence")
        .map(|value| {
            usize::try_from(integer(value, &format!("{path}.occurrence"))?)
                .ok()
                .filter(|value| *value > 0)
                .ok_or_else(|| {
                    Error::new(format!("{path}.occurrence"), "occurrence must be positive")
                })
        })
        .transpose()
}

fn parse_ducking(value: &Value) -> Result<Vec<Ducking>> {
    array(value, "mix.ducking")?
        .iter()
        .enumerate()
        .map(|(index, value)| {
            let path = format!("mix.ducking[{index}]");
            fields(
                value,
                &[
                    "from",
                    "to",
                    "section",
                    "occurrence",
                    "depth_db",
                    "release_quarters",
                ],
                &path,
            )?;
            let section = optional_string(value, "section", &path)?;
            let occurrence = occurrence(value, &path)?;
            if occurrence.is_some() && section.is_none() {
                return Err(Error::new(
                    format!("{path}.occurrence"),
                    "occurrence requires a section",
                ));
            }
            let depth_path = format!("{path}.depth_db");
            let depth_db = number(required(value, "depth_db", &path)?, &depth_path)?;
            if depth_db >= 0.0 {
                return Err(Error::new(depth_path, "ducking depth must be negative"));
            }
            let release_path = format!("{path}.release_quarters");
            let release_quarters =
                time::rational(required(value, "release_quarters", &path)?, &release_path)?;
            if release_quarters <= BigRational::from_integer(BigInt::from(0)) {
                return Err(Error::new(release_path, "release must be positive"));
            }
            Ok(Ducking {
                from: text(value, "from", &path)?,
                to: text(value, "to", &path)?,
                section,
                occurrence,
                depth_db,
                release_quarters,
            })
        })
        .collect()
}

/// Expands `mix.ducking` into Track volume automation of each ducked track.
///
/// Every trigger note drops the track from its own gain by `depth_db` and
/// returns linearly over `release_quarters`; a note during a release drops
/// again from the current position of the curve.
///
/// # Errors
/// Returns an error for undefined tracks or sections, conflicting
/// declarations, or a target that already has volume automation.
pub(in crate::score) fn ducking_lanes(plan: &ScorePlan) -> Result<Vec<AutomationLane>> {
    let Some(mix) = &plan.mix else {
        return Ok(Vec::new());
    };
    let mut lanes = Vec::new();
    for entries in ducking_by_target(mix) {
        validate_ducking(plan, &entries)?;
        lanes.extend(ducking_lane(plan, mix, &entries)?);
    }
    Ok(lanes)
}

/// Groups the ducking declarations, with their index, by the track they duck.
fn ducking_by_target(mix: &Mix) -> Vec<Vec<(usize, &Ducking)>> {
    let mut targets = BTreeMap::<&str, Vec<_>>::new();
    for (index, item) in mix.ducking.iter().enumerate() {
        targets.entry(&item.to).or_default().push((index, item));
    }
    targets.into_values().collect()
}

/// A track that ducks under the notes of one trigger instrument.
pub(crate) struct DuckedTrack<'a> {
    pub(crate) from: &'a str,
    pub(crate) to: &'a str,
    pub(crate) dips: Vec<DuckingDip>,
}

/// One trigger note and the recovery it starts, in plan ticks.
pub(crate) struct DuckingDip {
    pub(crate) start_tick: u64,
    /// Where the recovery completes unless another dip interrupts it.
    pub(crate) end_tick: u64,
    pub(crate) depth_db: f64,
    /// Index of the declaration in effect.
    declaration: usize,
}

/// Returns every track a compiled Score ducks.
pub(crate) fn ducked_tracks(plan: &ScorePlan) -> Result<Vec<DuckedTrack<'_>>> {
    let Some(mix) = &plan.mix else {
        return Ok(Vec::new());
    };
    ducking_by_target(mix)
        .into_iter()
        .map(|entries| {
            let first = entries[0].1;
            Ok(DuckedTrack {
                from: &first.from,
                to: &first.to,
                dips: ducking_dips(plan, &entries)?,
            })
        })
        .collect()
}

/// Whether `id` names a kit track.
fn is_kit(plan: &ScorePlan, id: &str) -> bool {
    plan.kits.contains_key(id)
}

/// Whether `id` names an instrument track, i.e. an instrument outside every kit.
fn is_instrument_track(plan: &ScorePlan, id: &str) -> bool {
    plan.instruments.contains_key(id) && !plan.kit_members.contains_key(id)
}

/// Whether `id` names a track of the Score: a kit or an instrument track.
fn is_track(plan: &ScorePlan, id: &str) -> bool {
    is_kit(plan, id) || is_instrument_track(plan, id)
}

fn validate_ducking(plan: &ScorePlan, entries: &[(usize, &Ducking)]) -> Result<()> {
    let trigger = &entries[0].1.from;
    let mut scopes = BTreeSet::new();
    for (index, item) in entries {
        let path = format!("mix.ducking[{index}]");
        let to = &item.to;
        if !is_track(plan, to) {
            return Err(Error::new(
                format!("{path}.to"),
                "undefined ducking target track",
            ));
        }
        if !plan.instruments.contains_key(&item.from) {
            return Err(Error::new(
                format!("{path}.from"),
                "undefined ducking trigger instrument",
            ));
        }
        if plan.audio_instruments.contains(&item.from) {
            return Err(Error::new(
                format!("{path}.from"),
                "ducking trigger cannot be an audio instrument",
            ));
        }
        if item.from == *to || plan.kit_members.get(&item.from) == Some(to) {
            return Err(Error::new(
                format!("{path}.from"),
                "ducking trigger and target cannot be the same track",
            ));
        }
        if item.from != *trigger {
            return Err(Error::new(
                format!("{path}.from"),
                "a track ducks from one trigger instrument",
            ));
        }
        if let Some(section) = &item.section {
            let count = plan
                .sections
                .iter()
                .filter(|occurrence| occurrence.section == *section)
                .count();
            if count == 0 {
                return Err(Error::new(
                    format!("{path}.section"),
                    "section does not occur in form",
                ));
            }
            if item.occurrence.is_some_and(|n| n > count) {
                return Err(Error::new(
                    format!("{path}.occurrence"),
                    "section occurrence is outside form",
                ));
            }
        }
        if !scopes.insert((item.section.as_deref(), item.occurrence)) {
            return Err(Error::new(path, "duplicate ducking scope for the track"));
        }
        if plan.automation.iter().any(|lane| {
            matches!(&lane.target, AutomationTarget::Track {
                owner: Owner::Instrument(id) | Owner::Kit(id),
                parameter,
            } if id == to && parameter == "volume")
        }) {
            return Err(Error::new(
                format!("{path}.to"),
                "ducking target already has volume automation",
            ));
        }
    }
    Ok(())
}

/// The 1-based occurrence number of every section in form order.
pub(super) fn occurrence_numbers(plan: &ScorePlan) -> Vec<usize> {
    let mut counts = BTreeMap::<&str, usize>::new();
    plan.sections
        .iter()
        .map(|occurrence| {
            let count = counts.entry(occurrence.section.as_str()).or_default();
            *count += 1;
            *count
        })
        .collect()
}

/// Finds the declaration in effect at every trigger note and how long its dip lasts.
fn ducking_dips(plan: &ScorePlan, entries: &[(usize, &Ducking)]) -> Result<Vec<DuckingDip>> {
    let numbers = occurrence_numbers(plan);
    // A declaration naming the occurrence wins over its section, which wins over the whole song.
    let scopes: Vec<_> = plan
        .sections
        .iter()
        .zip(numbers)
        .map(|(occurrence, number)| {
            entries
                .iter()
                .filter(|(_, item)| {
                    item.section
                        .as_ref()
                        .is_none_or(|section| *section == occurrence.section)
                        && item.occurrence.is_none_or(|n| n == number)
                })
                .max_by_key(|(_, item)| (item.section.is_some(), item.occurrence.is_some()))
                .copied()
        })
        .collect();
    let mut triggers: Vec<u64> = plan
        .lanes
        .iter()
        .filter(|lane| lane.id == entries[0].1.from)
        .flat_map(|lane| &lane.pattern.events)
        .filter_map(|event| match event {
            MusicalEvent::Note { tick, .. } => Some(*tick),
            _ => None,
        })
        .collect();
    triggers.sort_unstable();
    triggers.dedup();

    triggers
        .into_iter()
        .filter_map(|tick| {
            let section = plan.sections.iter().position(|occurrence| {
                (occurrence.start_tick..occurrence.end_tick).contains(&tick)
            })?;
            scopes[section].map(|declaration| (tick, declaration))
        })
        .map(|(tick, (declaration, item))| {
            Ok(DuckingDip {
                start_tick: tick,
                end_tick: tick + time::tick(&item.release_quarters, plan.ticks_per_beat)?,
                depth_db: item.depth_db,
                declaration,
            })
        })
        .collect()
}

fn ducking_lane(
    plan: &ScorePlan,
    mix: &Mix,
    entries: &[(usize, &Ducking)],
) -> Result<Option<AutomationLane>> {
    let first = entries[0].1;
    let base = if is_kit(plan, &first.to) {
        mix.tracks.get(&first.to).and_then(|track| track.gain_db)
    } else {
        plan.lanes
            .iter()
            .find(|lane| lane.id == first.to)
            .map(|lane| lane.gain_db)
            .or_else(|| {
                plan.instruments[&first.to]
                    .get("gain_db")
                    .and_then(Value::as_f64)
            })
    }
    .unwrap_or(0.0);
    let owner = if is_kit(plan, &first.to) {
        Owner::Kit(first.to.clone())
    } else {
        Owner::Instrument(first.to.clone())
    };
    let mut points: Vec<(u64, f64)> = Vec::new();
    // The trigger, its dipped value, and the tick where its release completes.
    let mut previous: Option<(u64, f64, u64)> = None;
    for dip in ducking_dips(plan, entries)? {
        let tick = dip.start_tick;
        let ducked = gain(
            base + dip.depth_db,
            &format!("mix.ducking[{}].depth_db", dip.declaration),
        )?;
        if let Some((previous_tick, previous_value, previous_end)) = previous {
            if previous_end < tick {
                points.push((previous_end, base));
                if previous_end < tick - 1 {
                    points.push((tick - 1, base));
                }
            } else if tick - 1 > previous_tick {
                let ratio =
                    (tick - 1 - previous_tick) as f64 / (previous_end - previous_tick) as f64;
                points.push((tick - 1, previous_value + (base - previous_value) * ratio));
            }
        } else if tick > 0 {
            points.push((tick - 1, base));
        }
        points.push((tick, ducked));
        previous = Some((tick, ducked, dip.end_tick));
    }
    if let Some((_, _, end)) = previous.filter(|(_, _, end)| *end < plan.length_ticks) {
        points.push((end, base));
    }

    let source = PointSource::field(format!("mix.ducking[{}]", entries[0].0));
    Ok((!points.is_empty()).then(|| AutomationLane {
        target: AutomationTarget::Track {
            owner,
            parameter: "volume".to_owned(),
        },
        path: source.path.clone(),
        points: points
            .into_iter()
            .map(|(tick, value)| LanePoint {
                tick,
                value: ParameterValue::Number(value),
                ramp: true,
                source: source.clone(),
            })
            .collect(),
    }))
}

/// Checks that the owner of a track, bus, or effect chain is defined.
pub(super) fn check_owner(plan: &ScorePlan, mix: &Mix, owner: &Owner, path: &str) -> Result<()> {
    let exists = match owner {
        Owner::Instrument(id) => is_instrument_track(plan, id),
        Owner::Kit(id) => is_kit(plan, id),
        Owner::Bus(id) => mix.buses.contains_key(id),
        Owner::Master => true,
    };
    if !exists {
        return Err(Error::new(path, "undefined owner"));
    }
    Ok(())
}

/// Checks that an effect is defined in the chain of its owner.
pub(super) fn check_effect(
    plan: &ScorePlan,
    mix: &Mix,
    effect: &EffectRef,
    path: &str,
) -> Result<()> {
    check_owner(plan, mix, &effect.owner, path)?;
    let chain = match &effect.owner {
        Owner::Instrument(id) => plan
            .production_effects
            .get(id)
            .map(Vec::as_slice)
            .unwrap_or_default(),
        Owner::Kit(id) => &plan.kits[id].effects,
        Owner::Bus(id) => &mix.buses[id].effects,
        Owner::Master => &mix.master_effects,
    };
    if !chain.iter().any(|item| item.id == effect.id) {
        return Err(Error::new(path, "undefined effect id for owner"));
    }
    Ok(())
}

pub(in crate::score) fn validate(plan: &ScorePlan) -> Result<()> {
    let Some(mix) = &plan.mix else {
        return Ok(());
    };
    if !(-90.0..=0.0).contains(&mix.master_gain_db) {
        return Err(Error::new(
            "mix.master.gain_db",
            "master gain must be between -90 and 0 dB",
        ));
    }
    for (id, track) in &mix.tracks {
        let path = format!("mix.tracks.{id}");
        if !is_track(plan, id) {
            return Err(Error::new(&path, "undefined mix track"));
        }
        if !is_kit(plan, id) && (track.gain_db.is_some() || track.pan.is_some()) {
            return Err(Error::new(
                &path,
                "gain and pan for an instrument must be specified on the instrument",
            ));
        }
        if let Some(output) = &track.output
            && output != "master"
            && mix
                .buses
                .get(output)
                .is_none_or(|bus| bus.kind != BusKind::Group)
        {
            return Err(Error::new(
                format!("{path}.output"),
                "output must name a group bus or master",
            ));
        }
        for bus in track.sends.keys() {
            if mix
                .buses
                .get(bus)
                .is_none_or(|bus| bus.kind != BusKind::Return)
            {
                return Err(Error::new(
                    format!("{path}.sends.{bus}"),
                    "send must name a return bus",
                ));
            }
        }
    }
    let mut sidechains = std::collections::BTreeSet::new();
    for (index, item) in mix.sidechain.iter().enumerate() {
        let path = format!("mix.sidechain[{index}]");
        if !is_track(plan, &item.from) {
            return Err(Error::new(
                format!("{path}.from"),
                "undefined sidechain source track",
            ));
        }
        check_effect(plan, mix, &item.to, &format!("{path}.to"))?;
        if matches!(&item.to.owner, Owner::Instrument(id) | Owner::Kit(id) if id == &item.from) {
            return Err(Error::new(
                format!("{path}.to"),
                "sidechain source and target cannot be the same track",
            ));
        }
        if !sidechains.insert((item.from.clone(), item.to.clone())) {
            return Err(Error::new(path, "duplicate sidechain route"));
        }
    }
    Ok(())
}
