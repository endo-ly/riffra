//! Comparison of two song revisions in musical terms.
//!
//! [`diff_songs`] lists what changed between two [`CreativeSession`]s as
//! subjects (tracks, notes, devices, ...) with the bar-aligned range each
//! change is heard in. The comparison is pure: it reads no file and never
//! matches notes by their ids.

use crate::DomainError;
use crate::domain::arrangement::{
    AudioClip, AutomationLane, AutomationTarget, EffectOwner, InstrumentControlEventKind, MidiClip,
    MidiEventKind, MixBus, TimelineRegion, Track,
};
use crate::domain::ids::{AutomationLaneId, ClipId, DeviceId, SendId, SidechainSendId, TrackId};
use crate::domain::instrument::{
    InternalInstrumentResource, TrackInstrument, TrackInstrumentSource,
};
use crate::domain::music::{HarmonyEvent, MusicalFraction, MusicalPosition};
use crate::domain::plugin::{EffectDevice, EffectDeviceSource, InternalParamValue, Vst3Plugin};
use crate::domain::session::CreativeSession;
use crate::domain::timeline::{ProjectTimebase, TimelineTick};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::convert::Infallible;
use ts_rs::TS;

/// Changes from one song revision to another.
#[derive(Clone, Debug, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SongDiff {
    /// PPQ of every tick in this diff; it is the PPQ of the `to` revision.
    pub ppq: u32,
    pub changes: Vec<Change>,
    pub groups: Vec<ChangeGroup>,
}

/// One changed subject.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct Change {
    pub subject: ChangeSubject,
    pub kind: ChangeKind,
    /// Field-level changes of a modified subject; empty for added and removed subjects.
    pub fields: Vec<FieldChange>,
    /// Bar-aligned range the change is heard in.
    pub range: TickRange,
}

/// How a subject differs between the two revisions.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum ChangeKind {
    Added,
    Removed,
    Modified,
}

/// One field that differs between the two revisions of a subject.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct FieldChange {
    /// camelCase field name, such as `gainDb` or `state`.
    pub field: String,
    #[ts(type = "unknown")]
    pub before: Option<serde_json::Value>,
    #[ts(type = "unknown")]
    pub after: Option<serde_json::Value>,
}

/// A half-open tick range (`start_tick < end_tick`).
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TickRange {
    pub start_tick: u64,
    pub end_tick: u64,
}

/// The thing a change is about.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
#[ts(rename_all_fields = "camelCase")]
pub enum ChangeSubject {
    /// Project name and master settings.
    Project,
    /// PPQ, tempo map, and meter map.
    Timebase,
    /// A named timeline range.
    Region { region_id: String, name: String },
    /// A harmony event, identified by its start.
    Harmony { start_tick: u64 },
    /// A timeline track.
    Track { track_id: TrackId, name: String },
    /// An instrument or effect of a track, bus, or master.
    Device {
        owner: DeviceOwner,
        device_id: DeviceId,
        name: String,
    },
    /// A group or return bus.
    Bus { bus_id: String, name: String },
    /// A send to a return bus.
    Send { send_id: SendId },
    /// A sidechain send to an effect.
    Sidechain { send_id: SidechainSendId },
    /// A MIDI clip, without its notes.
    MidiClip {
        track_id: TrackId,
        clip_id: ClipId,
        name: String,
    },
    /// A note; `before` is `None` when added and `after` is `None` when removed.
    Note {
        track_id: TrackId,
        before: Option<NoteValue>,
        after: Option<NoteValue>,
    },
    /// A MIDI or instrument control event; `event` is its kind name, such as `controlChange`.
    MidiEvent {
        track_id: TrackId,
        tick: u64,
        event: String,
    },
    /// An audio clip.
    AudioClip {
        track_id: TrackId,
        clip_id: ClipId,
        name: String,
    },
    /// An automation lane; `target` reads like `trackMix/<track id>/volume`.
    Automation {
        lane_id: AutomationLaneId,
        target: String,
    },
}

/// The channel that hosts a device.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize, TS, schemars::JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
#[ts(rename_all_fields = "camelCase")]
pub enum DeviceOwner {
    /// A timeline track.
    Track { track_id: TrackId },
    /// A group or return bus.
    Bus { bus_id: String },
    /// The master channel.
    Master,
}

impl DeviceOwner {
    /// Returns the effect chain owner of this channel.
    pub fn effect_owner(&self) -> EffectOwner {
        match self {
            Self::Track { track_id } => EffectOwner::Track {
                id: track_id.clone(),
            },
            Self::Bus { bus_id } => EffectOwner::Bus { id: bus_id.clone() },
            Self::Master => EffectOwner::Master,
        }
    }
}

impl From<EffectOwner> for DeviceOwner {
    fn from(owner: EffectOwner) -> Self {
        match owner {
            EffectOwner::Track { id } => Self::Track { track_id: id },
            EffectOwner::Bus { id } => Self::Bus { bus_id: id },
            EffectOwner::Master => Self::Master,
        }
    }
}

/// One note in absolute ticks of the diff's PPQ.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct NoteValue {
    pub start_tick: u64,
    pub duration_ticks: u64,
    pub pitch: u8,
    pub velocity: u8,
    pub channel: u8,
}

/// Changes shown together in a list.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ChangeGroup {
    pub track_id: Option<TrackId>,
    pub range: TickRange,
    /// Indices into `SongDiff::changes`.
    pub changes: Vec<usize>,
    pub notes_added: usize,
    pub notes_removed: usize,
    pub notes_modified: usize,
}

/// Compares two song revisions.
///
/// Ticks of `from` are converted to the PPQ of `to`. Only the song is
/// compared; recording records and work state are not.
///
/// # Errors
///
/// Returns an error when the timebase of `to` cannot express a musical
/// position of the diff.
pub fn diff_songs(from: &CreativeSession, to: &CreativeSession) -> Result<SongDiff, DomainError> {
    let ppq = to.arrangement.timebase.ppq;
    let from_ppq = from.arrangement.timebase.ppq;
    let from = if from_ppq == ppq {
        Cow::Borrowed(from)
    } else {
        Cow::Owned(rescaled(from, ppq))
    };
    let mut differ = Differ::new(&from, from_ppq, to);
    differ.project()?;
    differ.timebase()?;
    differ.regions()?;
    differ.harmony()?;
    differ.tracks()?;
    differ.devices()?;
    differ.buses()?;
    differ.sends()?;
    differ.midi_clips()?;
    differ.audio_clips()?;
    differ.automation()?;
    Ok(SongDiff {
        ppq,
        groups: differ.groups()?,
        changes: differ.changes,
    })
}

/// Returns the tick where the Entire Arrangement ends.
pub fn entire_arrangement_end_tick(session: &CreativeSession) -> u64 {
    let timebase = &session.arrangement.timebase;
    let audio_end = session
        .arrangement
        .audio_clips
        .iter()
        .map(|clip| audio_clip_end_tick(timebase, clip))
        .max()
        .unwrap_or(0);
    let midi_end = session
        .arrangement
        .midi_clips
        .iter()
        .map(|clip| clip.start_tick.0.saturating_add(clip.duration_ticks))
        .max()
        .unwrap_or(0);
    audio_end
        .max(midi_end)
        .max(session.settings.mixdown.musical_end_tick)
}

fn audio_clip_end_tick(timebase: &ProjectTimebase, clip: &AudioClip) -> u64 {
    timebase
        .seconds_to_ticks(
            timebase.ticks_to_seconds(clip.start_tick.0)
                + clip.timeline_duration.frames as f64
                    / f64::from(clip.timeline_duration.sample_rate),
        )
        .0
}

/// Converts a tick to another PPQ. The result equals `timeline::rescale_tick`
/// where that is exact and rounds half up otherwise, so the comparison is total.
fn rescale_nearest(tick: u64, from_ppq: u32, to_ppq: u32) -> u64 {
    let numerator = u128::from(tick) * u128::from(to_ppq);
    let denominator = u128::from(from_ppq);
    let remainder = numerator % denominator;
    let rounded = numerator / denominator + u128::from(remainder >= denominator - remainder);
    u64::try_from(rounded).unwrap_or(u64::MAX)
}

fn rescaled(session: &CreativeSession, ppq: u32) -> CreativeSession {
    let previous = session.arrangement.timebase.ppq;
    let scale = |tick| rescale_nearest(tick, previous, ppq);
    let mut session = session.clone();
    let Ok(()) = session
        .arrangement
        .map_ticks(|tick| Ok::<_, Infallible>(scale(tick)));
    session.arrangement.timebase.ppq = ppq;
    let mixdown = &mut session.settings.mixdown;
    mixdown.musical_end_tick = scale(mixdown.musical_end_tick);
    session
}

/// Start and end ticks before bar alignment.
type Span = (u64, u64);

fn cover(spans: impl IntoIterator<Item = Span>) -> Option<Span> {
    spans
        .into_iter()
        .reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))
}

/// Builds a span function from the span of one item.
fn span_of<'a, T: 'a>(of: impl Fn(&'a T) -> Span) -> impl Fn(Option<&'a T>, Option<&'a T>) -> Span {
    move |from, to| {
        cover(from.into_iter().chain(to).map(&of))
            .expect("a change has an item on at least one side")
    }
}

/// A change before its range is aligned to bars.
struct Found {
    subject: ChangeSubject,
    kind: ChangeKind,
    fields: Vec<FieldChange>,
    span: Span,
}

/// Items of both revisions paired by successive keys.
struct Pairing<'a, T> {
    pairs: Vec<(&'a T, &'a T)>,
    removed: Vec<&'a T>,
    added: Vec<&'a T>,
}

impl<'a, T> Pairing<'a, T> {
    fn new(from: impl IntoIterator<Item = &'a T>, to: impl IntoIterator<Item = &'a T>) -> Self {
        Self {
            pairs: Vec::new(),
            removed: from.into_iter().collect(),
            added: to.into_iter().collect(),
        }
    }

    /// Pairs unpaired items with equal keys; items sharing a key pair in order.
    fn by<K: Ord>(self, key: impl Fn(&'a T) -> K) -> Self {
        self.pair(key, false)
    }

    /// Pairs unpaired items whose key is held by exactly one item on each side.
    fn by_unique<K: Ord>(self, key: impl Fn(&'a T) -> K) -> Self {
        self.pair(key, true)
    }

    fn pair<K: Ord>(mut self, key: impl Fn(&'a T) -> K, unique: bool) -> Self {
        let removed = std::mem::take(&mut self.removed);
        let added = std::mem::take(&mut self.added);
        let removed_keys: Vec<K> = removed.iter().map(|&item| key(item)).collect();
        let mut removed_counts: BTreeMap<&K, usize> = BTreeMap::new();
        for key in &removed_keys {
            *removed_counts.entry(key).or_default() += 1;
        }
        let mut candidates: BTreeMap<K, VecDeque<usize>> = BTreeMap::new();
        for (index, &item) in added.iter().enumerate() {
            candidates.entry(key(item)).or_default().push_back(index);
        }
        let mut taken = vec![false; added.len()];
        for (item, key) in removed.into_iter().zip(&removed_keys) {
            let partner = candidates
                .get_mut(key)
                .filter(|slots| !unique || (slots.len() == 1 && removed_counts[key] == 1))
                .and_then(VecDeque::pop_front);
            match partner {
                Some(index) => {
                    taken[index] = true;
                    self.pairs.push((item, added[index]));
                }
                None => self.removed.push(item),
            }
        }
        self.added = added
            .into_iter()
            .zip(taken)
            .filter_map(|(item, taken)| (!taken).then_some(item))
            .collect();
        self
    }
}

/// Turns a pairing into changes: paired items with differing fields are
/// modified, the rest are removed or added.
fn classify<'a, T>(
    pairing: &Pairing<'a, T>,
    subject: impl Fn(&'a T) -> ChangeSubject,
    fields: impl Fn(&'a T, &'a T) -> Vec<FieldChange>,
    span: impl Fn(Option<&'a T>, Option<&'a T>) -> Span,
) -> Vec<Found> {
    let modified = pairing.pairs.iter().filter_map(|&(from, to)| {
        let fields = fields(from, to);
        (!fields.is_empty()).then(|| Found {
            subject: subject(to),
            kind: ChangeKind::Modified,
            fields,
            span: span(Some(from), Some(to)),
        })
    });
    let removed = pairing.removed.iter().map(|&item| Found {
        subject: subject(item),
        kind: ChangeKind::Removed,
        fields: Vec::new(),
        span: span(Some(item), None),
    });
    let added = pairing.added.iter().map(|&item| Found {
        subject: subject(item),
        kind: ChangeKind::Added,
        fields: Vec::new(),
        span: span(None, Some(item)),
    });
    modified.chain(removed).chain(added).collect()
}

fn json<T: Serialize + ?Sized>(value: &T) -> Value {
    serde_json::to_value(value).expect("diffed values serialize to JSON")
}

fn field_change<T: Serialize + ?Sized>(field: &str, before: &T, after: &T) -> FieldChange {
    let present = |value: Value| (!value.is_null()).then_some(value);
    FieldChange {
        field: field.to_owned(),
        before: present(json(before)),
        after: present(json(after)),
    }
}

fn push_field<T: Serialize + PartialEq + ?Sized>(
    fields: &mut Vec<FieldChange>,
    field: &str,
    before: &T,
    after: &T,
) {
    if before != after {
        fields.push(field_change(field, before, after));
    }
}

/// The JSON fields of a value except `skip`.
fn fields_of<T: Serialize>(value: &T, skip: &[&str]) -> Map<String, Value> {
    let Value::Object(mut fields) = json(value) else {
        unreachable!("diffed structs serialize to JSON objects");
    };
    fields.retain(|name, _| !skip.contains(&name.as_str()));
    fields
}

fn changed_fields(before: &Map<String, Value>, after: &Map<String, Value>) -> Vec<FieldChange> {
    let absent = |fields: &Map<String, Value>, name: &str| {
        fields.get(name).filter(|value| !value.is_null()).cloned()
    };
    let only_after = after.keys().filter(|name| !before.contains_key(*name));
    before
        .keys()
        .chain(only_after)
        .filter_map(|name| {
            let (before, after) = (absent(before, name), absent(after, name));
            (before != after).then(|| FieldChange {
                field: name.clone(),
                before,
                after,
            })
        })
        .collect()
}

fn modified_fields<T: Serialize>(from: &T, to: &T, skip: &[&str]) -> Vec<FieldChange> {
    changed_fields(&fields_of(from, skip), &fields_of(to, skip))
}

/// An instrument or effect seen through the fields the diff compares.
#[derive(Clone, Copy)]
struct DeviceView<'a> {
    id: &'a DeviceId,
    name: &'a str,
    bypassed: bool,
    kind: &'static str,
    identifier: &'a str,
    plugin: Option<&'a Vst3Plugin>,
    parameters: Option<&'a BTreeMap<String, InternalParamValue>>,
}

fn instrument_view(instrument: &TrackInstrument) -> DeviceView<'_> {
    let (kind, identifier, plugin) = match &instrument.source {
        TrackInstrumentSource::Vst3(plugin) => ("vst3", plugin.path.as_str(), Some(plugin)),
        TrackInstrumentSource::Internal { resource, .. } => {
            let identifier = match resource {
                InternalInstrumentResource::BuiltInPreset { preset_id } => preset_id,
                InternalInstrumentResource::UserSnapshot { instrument_id, .. } => instrument_id,
            };
            ("internal", identifier.as_str(), None)
        }
    };
    DeviceView {
        id: &instrument.id,
        name: &instrument.name,
        bypassed: instrument.bypassed,
        kind,
        identifier,
        plugin,
        parameters: None,
    }
}

fn effect_view(effect: &EffectDevice) -> DeviceView<'_> {
    let (kind, identifier, plugin, parameters) = match &effect.source {
        EffectDeviceSource::Vst3(plugin) => ("vst3", plugin.path.as_str(), Some(plugin), None),
        EffectDeviceSource::Internal(internal) => (
            "internal",
            internal.effect_type.identifier(),
            None,
            Some(&internal.params),
        ),
    };
    DeviceView {
        id: &effect.id,
        name: &effect.name,
        bypassed: effect.bypassed,
        kind,
        identifier,
        plugin,
        parameters,
    }
}

fn device_chain<'a>(
    instrument: Option<&'a TrackInstrument>,
    effects: &'a [EffectDevice],
) -> Vec<DeviceView<'a>> {
    instrument
        .map(instrument_view)
        .into_iter()
        .chain(effects.iter().map(effect_view))
        .collect()
}

fn device_fields(before: &DeviceView, after: &DeviceView) -> Vec<FieldChange> {
    let mut fields = Vec::new();
    push_field(&mut fields, "kind", &before.kind, &after.kind);
    push_field(
        &mut fields,
        "identifier",
        &before.identifier,
        &after.identifier,
    );
    push_field(&mut fields, "bypassed", &before.bypassed, &after.bypassed);
    if let (Some(before), Some(after)) = (before.parameters, after.parameters) {
        push_field(&mut fields, "parameters", before, after);
    }
    if let (Some(before), Some(after)) = (before.plugin, after.plugin) {
        push_field(
            &mut fields,
            "parameterValues",
            &before.parameter_values,
            &after.parameter_values,
        );
        // The state is large and unreadable, so only the fact of a change is reported.
        if before.state_data != after.state_data {
            fields.push(FieldChange {
                field: "state".to_owned(),
                before: None,
                after: None,
            });
        }
    }
    fields
}

fn lane_fields(lane: &AutomationLane) -> Map<String, Value> {
    let mut fields = fields_of(lane, &["id", "points"]);
    let points = lane
        .points
        .iter()
        .map(|point| serde_json::json!({ "tick": point.tick.0, "value": point.value }))
        .collect();
    fields.insert("points".to_owned(), Value::Array(points));
    fields
}

/// Span of the points that differ, up to the next point that follows them.
fn lane_span(from: Option<&AutomationLane>, to: Option<&AutomationLane>) -> Option<Span> {
    let points = |lane: Option<&AutomationLane>| -> BTreeSet<(u64, u64)> {
        lane.into_iter()
            .flat_map(|lane| &lane.points)
            .map(|point| (point.tick.0, point.value.to_bits()))
            .collect()
    };
    let (before, after) = (points(from), points(to));
    let differing: Vec<u64> = before
        .symmetric_difference(&after)
        .map(|&(tick, _)| tick)
        .collect();
    let (Some(&first), Some(&last)) = (differing.iter().min(), differing.iter().max()) else {
        return cover(before.union(&after).map(|&(tick, _)| (tick, tick)));
    };
    let next = to.or(from).and_then(|lane| {
        lane.points
            .iter()
            .map(|point| point.tick.0)
            .filter(|&tick| tick > last)
            .min()
    });
    Some((first, next.unwrap_or(last)))
}

fn plain_name<T: Serialize>(value: &T) -> String {
    match json(value) {
        Value::String(name) => name,
        other => other.to_string(),
    }
}

/// Ticks of the items that only one of the two lists holds.
fn differing_ticks<T: PartialEq>(before: &[T], after: &[T], tick: impl Fn(&T) -> u64) -> Vec<u64> {
    let only_in = |items: &[T], other: &[T]| {
        items
            .iter()
            .filter(|item| !other.contains(item))
            .map(&tick)
            .collect::<Vec<_>>()
    };
    [only_in(before, after), only_in(after, before)].concat()
}

fn describe_target(target: &AutomationTarget) -> String {
    match target {
        AutomationTarget::TrackMix {
            track_id,
            parameter,
        } => format!("trackMix/{track_id}/{}", plain_name(parameter)),
        AutomationTarget::BusMix { bus_id, parameter } => {
            format!("busMix/{bus_id}/{}", plain_name(parameter))
        }
        AutomationTarget::MasterGain => "masterGain".to_owned(),
        AutomationTarget::SendLevel { send_id } => format!("sendLevel/{send_id}"),
        AutomationTarget::SidechainSendLevel { sidechain_send_id } => {
            format!("sidechainSendLevel/{sidechain_send_id}")
        }
        AutomationTarget::DeviceParameter {
            device_id,
            parameter_id,
        } => format!("deviceParameter/{device_id}/{parameter_id}"),
    }
}

fn subject_track(subject: &ChangeSubject) -> Option<&TrackId> {
    match subject {
        ChangeSubject::Track { track_id, .. }
        | ChangeSubject::Device {
            owner: DeviceOwner::Track { track_id },
            ..
        }
        | ChangeSubject::MidiClip { track_id, .. }
        | ChangeSubject::Note { track_id, .. }
        | ChangeSubject::MidiEvent { track_id, .. }
        | ChangeSubject::AudioClip { track_id, .. } => Some(track_id),
        _ => None,
    }
}

/// Returns the start of the bar holding `tick`, or of the next bar.
fn bar_boundary(timebase: &ProjectTimebase, tick: u64, next: bool) -> Result<u64, DomainError> {
    let bar = timebase
        .tick_to_musical_position(TimelineTick(tick))?
        .bar
        .saturating_add(u32::from(next));
    let position = MusicalPosition::new(bar, 1, MusicalFraction::default())?;
    Ok(timebase.musical_position_to_tick(position)?.0)
}

/// MIDI clips of one track whose notes and events are matched together.
struct Collection<'a> {
    track_id: &'a TrackId,
    from: Vec<&'a MidiClip>,
    to: Vec<&'a MidiClip>,
    /// Whether positions are measured from the clip start, which holds for
    /// clips paired by id; other clips are compared by absolute position.
    relative: bool,
}

/// A note with the position it is matched by.
struct Note {
    position: u64,
    value: NoteValue,
}

fn collected_notes(clips: &[&MidiClip], relative: bool) -> Vec<Note> {
    let mut notes: Vec<Note> = clips
        .iter()
        .flat_map(|clip| {
            clip.notes.iter().map(move |note| {
                let start_tick = clip.start_tick.0.saturating_add(note.start_tick.0);
                Note {
                    position: if relative {
                        note.start_tick.0
                    } else {
                        start_tick
                    },
                    value: NoteValue {
                        start_tick,
                        duration_ticks: note.duration_ticks,
                        pitch: note.note,
                        velocity: note.velocity,
                        channel: note.channel,
                    },
                }
            })
        })
        .collect();
    notes.sort_by_key(|note| {
        let value = note.value;
        (
            note.position,
            value.pitch,
            value.duration_ticks,
            value.velocity,
            value.channel,
        )
    });
    notes
}

/// One round of note pairing: notes sharing a `group` pair with the candidate
/// whose `coordinate` is nearest, within `tolerance`.
struct Pass {
    group: fn(&Note) -> [u64; 5],
    coordinate: fn(&Note) -> u64,
    tolerance: u64,
}

/// Pairs notes, both lists sorted by position, in five stages: identical,
/// same position and pitch, same position and duration, same pitch and
/// duration within a beat, and the rest (unpaired). Returns the index pairs,
/// then the unpaired indices of `from` and of `to`.
fn pair_notes(
    from: &[Note],
    to: &[Note],
    ppq: u32,
) -> (Vec<(usize, usize)>, Vec<usize>, Vec<usize>) {
    let passes = [
        Pass {
            group: |note| {
                let value = note.value;
                [
                    note.position,
                    value.duration_ticks,
                    value.pitch.into(),
                    value.velocity.into(),
                    value.channel.into(),
                ]
            },
            coordinate: |_| 0,
            tolerance: u64::MAX,
        },
        Pass {
            group: |note| [note.position, note.value.pitch.into(), 0, 0, 0],
            coordinate: |_| 0,
            tolerance: u64::MAX,
        },
        Pass {
            group: |note| [note.position, note.value.duration_ticks, 0, 0, 0],
            coordinate: |note| note.value.pitch.into(),
            tolerance: u64::MAX,
        },
        Pass {
            group: |note| [note.value.pitch.into(), note.value.duration_ticks, 0, 0, 0],
            coordinate: |note| note.position,
            tolerance: ppq.into(),
        },
    ];
    let mut unpaired_from: Vec<usize> = (0..from.len()).collect();
    let mut free_to = vec![true; to.len()];
    let mut pairs = Vec::new();
    for pass in &passes {
        let mut groups: HashMap<[u64; 5], BTreeSet<(u64, usize)>> = HashMap::new();
        for (index, note) in to.iter().enumerate().filter(|&(index, _)| free_to[index]) {
            groups
                .entry((pass.group)(note))
                .or_default()
                .insert(((pass.coordinate)(note), index));
        }
        unpaired_from.retain(|&index| {
            let note = &from[index];
            let Some(candidates) = groups.get_mut(&(pass.group)(note)) else {
                return true;
            };
            let target = (pass.coordinate)(note);
            let below = candidates.range(..=(target, usize::MAX)).next_back();
            let above = candidates.range((target, 0)..).next();
            let nearest = [below, above]
                .into_iter()
                .flatten()
                .copied()
                .filter(|&(coordinate, _)| coordinate.abs_diff(target) <= pass.tolerance)
                .min_by_key(|&(coordinate, to)| (coordinate.abs_diff(target), coordinate, to));
            let Some(nearest) = nearest else {
                return true;
            };
            candidates.remove(&nearest);
            free_to[nearest.1] = false;
            pairs.push((index, nearest.1));
            false
        });
    }
    let unpaired_to = (0..to.len()).filter(|&index| free_to[index]).collect();
    (pairs, unpaired_from, unpaired_to)
}

fn note_fields(before: &Note, after: &Note) -> Vec<FieldChange> {
    let (b, a) = (before.value, after.value);
    let mut fields = Vec::new();
    if before.position != after.position && b.start_tick != a.start_tick {
        fields.push(field_change("startTick", &b.start_tick, &a.start_tick));
    }
    push_field(
        &mut fields,
        "durationTicks",
        &b.duration_ticks,
        &a.duration_ticks,
    );
    push_field(&mut fields, "pitch", &b.pitch, &a.pitch);
    push_field(&mut fields, "velocity", &b.velocity, &a.velocity);
    push_field(&mut fields, "channel", &b.channel, &a.channel);
    fields
}

fn note_changes(collection: &Collection, ppq: u32) -> Vec<Found> {
    let from = collected_notes(&collection.from, collection.relative);
    let to = collected_notes(&collection.to, collection.relative);
    let (pairs, removed, added) = pair_notes(&from, &to, ppq);
    let found = |before: Option<&Note>, after: Option<&Note>, kind, fields| {
        let values = || before.into_iter().chain(after).map(|note| note.value);
        Found {
            subject: ChangeSubject::Note {
                track_id: (*collection.track_id).clone(),
                before: before.map(|note| note.value),
                after: after.map(|note| note.value),
            },
            kind,
            fields,
            span: cover(values().map(|value| {
                (
                    value.start_tick,
                    value.start_tick.saturating_add(value.duration_ticks),
                )
            }))
            .expect("a note change has a note"),
        }
    };
    let modified = pairs.iter().filter_map(|&(before, after)| {
        let fields = note_fields(&from[before], &to[after]);
        (!fields.is_empty()).then(|| {
            found(
                Some(&from[before]),
                Some(&to[after]),
                ChangeKind::Modified,
                fields,
            )
        })
    });
    let removed = removed
        .iter()
        .map(|&index| found(Some(&from[index]), None, ChangeKind::Removed, Vec::new()));
    let added = added
        .iter()
        .map(|&index| found(None, Some(&to[index]), ChangeKind::Added, Vec::new()));
    modified.chain(removed).chain(added).collect()
}

/// A control event with the key that equal events share.
struct TimedEvent {
    absolute: u64,
    name: &'static str,
    key: String,
}

fn timed_event<T: Serialize>(
    clip: &MidiClip,
    relative: bool,
    tick: u64,
    name: &'static str,
    rest: &T,
) -> TimedEvent {
    let absolute = clip.start_tick.0.saturating_add(tick);
    let position = if relative { tick } else { absolute };
    TimedEvent {
        absolute,
        name,
        key: serde_json::to_string(&(position, rest)).expect("events serialize to JSON"),
    }
}

fn midi_event_name(kind: MidiEventKind) -> &'static str {
    match kind {
        MidiEventKind::ControlChange => "controlChange",
        MidiEventKind::PitchBend => "pitchBend",
        MidiEventKind::ChannelPressure => "channelPressure",
    }
}

fn control_event_name(kind: &InstrumentControlEventKind) -> &'static str {
    match kind {
        InstrumentControlEventKind::SustainPedal { .. } => "sustainPedal",
        InstrumentControlEventKind::PitchBend { .. } => "pitchBend",
        InstrumentControlEventKind::ModWheel { .. } => "modWheel",
        InstrumentControlEventKind::Aftertouch { .. } => "aftertouch",
        InstrumentControlEventKind::ParameterChange { .. } => "parameterChange",
        InstrumentControlEventKind::ParameterRamp { .. } => "parameterRamp",
        InstrumentControlEventKind::KeySwitch { .. } => "keySwitch",
        InstrumentControlEventKind::ControlChange { .. } => "controlChange",
    }
}

fn collected_events(clips: &[&MidiClip], relative: bool) -> Vec<TimedEvent> {
    clips
        .iter()
        .flat_map(|clip| {
            let events = clip.events.iter().map(move |event| {
                let rest = (event.channel, event.kind, event.data1, event.data2);
                timed_event(
                    clip,
                    relative,
                    event.tick.0,
                    midi_event_name(event.kind),
                    &rest,
                )
            });
            let controls = clip.instrument_control_events.iter().map(move |event| {
                let rest = (event.source_order, &event.kind);
                let name = control_event_name(&event.kind);
                timed_event(clip, relative, event.tick.0, name, &rest)
            });
            events.chain(controls)
        })
        .collect()
}

fn event_changes(collection: &Collection) -> Vec<Found> {
    let from = collected_events(&collection.from, collection.relative);
    let to = collected_events(&collection.to, collection.relative);
    let mut remaining: BTreeMap<String, Vec<TimedEvent>> = BTreeMap::new();
    for event in to {
        remaining.entry(event.key.clone()).or_default().push(event);
    }
    let removed: Vec<TimedEvent> = from
        .into_iter()
        .filter(|event| {
            remaining
                .get_mut(&event.key)
                .is_none_or(|equal| equal.pop().is_none())
        })
        .collect();
    let mut added: Vec<TimedEvent> = remaining.into_values().flatten().collect();
    added.sort_by_key(|event| event.absolute);
    let found = |event: TimedEvent, kind| Found {
        subject: ChangeSubject::MidiEvent {
            track_id: (*collection.track_id).clone(),
            tick: event.absolute,
            event: event.name.to_owned(),
        },
        kind,
        fields: Vec::new(),
        span: (event.absolute, event.absolute),
    };
    removed
        .into_iter()
        .map(|event| found(event, ChangeKind::Removed))
        .chain(
            added
                .into_iter()
                .map(|event| found(event, ChangeKind::Added)),
        )
        .collect()
}

struct Differ<'a> {
    /// The `from` song at the PPQ of `to`.
    from: &'a CreativeSession,
    to: &'a CreativeSession,
    from_ppq: u32,
    song_end: u64,
    tracks: Pairing<'a, Track>,
    buses: Pairing<'a, MixBus>,
    /// Id of each `from` track that has a counterpart, mapped to the counterpart's id.
    track_ids: HashMap<&'a TrackId, &'a TrackId>,
    from_extents: HashMap<&'a TrackId, Span>,
    to_extents: HashMap<&'a TrackId, Span>,
    changes: Vec<Change>,
}

impl<'a> Differ<'a> {
    fn new(from: &'a CreativeSession, from_ppq: u32, to: &'a CreativeSession) -> Self {
        let tracks = Pairing::new(&from.arrangement.tracks, &to.arrangement.tracks)
            .by(|track| &track.id)
            .by_unique(|track| (track.name.as_str(), track.kind as u8));
        let buses = Pairing::new(&from.arrangement.mixer.buses, &to.arrangement.mixer.buses)
            .by(|bus| bus.id.as_str())
            .by(|bus| (bus.name.as_str(), bus.kind as u8));
        let track_ids = tracks
            .pairs
            .iter()
            .map(|(from, to)| (&from.id, &to.id))
            .collect();
        Self {
            from,
            to,
            from_ppq,
            song_end: entire_arrangement_end_tick(to),
            tracks,
            buses,
            track_ids,
            from_extents: clip_extents(from),
            to_extents: clip_extents(to),
            changes: Vec::new(),
        }
    }

    fn whole(&self) -> Span {
        (0, self.song_end)
    }

    /// Id that identifies the track of a `from` item in the changes.
    fn track_id(&self, from_track_id: &'a TrackId) -> &'a TrackId {
        self.track_ids
            .get(from_track_id)
            .copied()
            .unwrap_or(from_track_id)
    }

    /// Aligns a span to bars of the `to` timebase.
    ///
    /// The end is cut at the song end unless the span starts at or after it.
    fn align(&self, (start, end): Span) -> Result<TickRange, DomainError> {
        let timebase = &self.to.arrangement.timebase;
        let end = if start < self.song_end {
            end.min(self.song_end)
        } else {
            end
        };
        let last_tick = end.max(start.saturating_add(1)) - 1;
        Ok(TickRange {
            start_tick: bar_boundary(timebase, start, false)?,
            end_tick: bar_boundary(timebase, last_tick, true)?,
        })
    }

    fn record(&mut self, found: impl IntoIterator<Item = Found>) -> Result<(), DomainError> {
        for Found {
            subject,
            kind,
            fields,
            span,
        } in found
        {
            let range = self.align(span)?;
            self.changes.push(Change {
                subject,
                kind,
                fields,
                range,
            });
        }
        Ok(())
    }

    fn project(&mut self) -> Result<(), DomainError> {
        let (from, to) = (self.from, self.to);
        let mut fields = Vec::new();
        push_field(
            &mut fields,
            "projectName",
            &from.project_name,
            &to.project_name,
        );
        push_field(
            &mut fields,
            "masterDb",
            &from.settings.master_db,
            &to.settings.master_db,
        );
        let (before, after) = (&from.settings.mixdown, &to.settings.mixdown);
        push_field(
            &mut fields,
            "musicalEndTick",
            &before.musical_end_tick,
            &after.musical_end_tick,
        );
        push_field(
            &mut fields,
            "fadeOutSeconds",
            &before.fade_out_seconds,
            &after.fade_out_seconds,
        );
        push_field(
            &mut fields,
            "mastering",
            &before.mastering,
            &after.mastering,
        );
        if !fields.is_empty() {
            self.record([Found {
                subject: ChangeSubject::Project,
                kind: ChangeKind::Modified,
                fields,
                span: self.whole(),
            }])?;
        }
        Ok(())
    }

    fn timebase(&mut self) -> Result<(), DomainError> {
        let before = &self.from.arrangement.timebase;
        let after = &self.to.arrangement.timebase;
        let mut fields = Vec::new();
        push_field(&mut fields, "ppq", &self.from_ppq, &after.ppq);
        push_field(
            &mut fields,
            "tempoChanges",
            &before.tempo_changes,
            &after.tempo_changes,
        );
        push_field(
            &mut fields,
            "timeSignatureChanges",
            &before.time_signature_changes,
            &after.time_signature_changes,
        );
        if fields.is_empty() {
            return Ok(());
        }
        let span_for = |changed: &[u64], after_ticks: Vec<u64>| -> Option<Span> {
            let (&first, &last) = (changed.iter().min()?, changed.iter().max()?);
            let next = after_ticks.into_iter().filter(|&tick| tick > last).min();
            Some((first, next.unwrap_or(self.song_end)))
        };
        let span = if self.from_ppq != after.ppq {
            self.whole()
        } else {
            let tempo_changed =
                differing_ticks(&before.tempo_changes, &after.tempo_changes, |c| c.tick);
            let meter_changed = differing_ticks(
                &before.time_signature_changes,
                &after.time_signature_changes,
                |c| c.tick,
            );
            cover(
                [
                    span_for(
                        &tempo_changed,
                        after.tempo_changes.iter().map(|c| c.tick).collect(),
                    ),
                    span_for(
                        &meter_changed,
                        after
                            .time_signature_changes
                            .iter()
                            .map(|c| c.tick)
                            .collect(),
                    ),
                ]
                .into_iter()
                .flatten(),
            )
            .unwrap_or_else(|| self.whole())
        };
        self.record([Found {
            subject: ChangeSubject::Timebase,
            kind: ChangeKind::Modified,
            fields,
            span,
        }])
    }

    fn regions(&mut self) -> Result<(), DomainError> {
        let (from, to) = (&self.from.arrangement, &self.to.arrangement);
        let pairing = Pairing::new(&from.regions, &to.regions)
            .by(|region| region.id.as_str())
            .by(|region| (region.name.as_str(), region.start_tick.0));
        let found = classify(
            &pairing,
            |region| ChangeSubject::Region {
                region_id: region.id.clone(),
                name: region.name.clone(),
            },
            |from, to| modified_fields(from, to, &["id"]),
            span_of(|region: &TimelineRegion| (region.start_tick.0, region.end_tick.0)),
        );
        self.record(found)
    }

    fn harmony(&mut self) -> Result<(), DomainError> {
        let (from, to) = (&self.from.arrangement, &self.to.arrangement);
        let pairing =
            Pairing::new(&from.harmony_events, &to.harmony_events).by(|event| event.start_tick.0);
        let found = classify(
            &pairing,
            |event| ChangeSubject::Harmony {
                start_tick: event.start_tick.0,
            },
            |from, to| modified_fields(from, to, &["id"]),
            span_of(|event: &HarmonyEvent| (event.start_tick.0, event.end_tick.0)),
        );
        self.record(found)
    }

    /// Span of the clips of a track in either revision, or the whole song when it has none.
    fn track_span(&self, from: Option<&Track>, to: Option<&Track>) -> Span {
        let extent = |track: Option<&Track>, extents: &HashMap<&TrackId, Span>| {
            track.and_then(|track| extents.get(&track.id).copied())
        };
        cover(
            [
                extent(from, &self.from_extents),
                extent(to, &self.to_extents),
            ]
            .into_iter()
            .flatten(),
        )
        .unwrap_or_else(|| self.whole())
    }

    fn tracks(&mut self) -> Result<(), DomainError> {
        let found = classify(
            &self.tracks,
            |track| ChangeSubject::Track {
                track_id: track.id.clone(),
                name: track.name.clone(),
            },
            |from, to| modified_fields(from, to, &["id", "instrument", "effects"]),
            |from, to| self.track_span(from, to),
        );
        self.record(found)
    }

    fn devices(&mut self) -> Result<(), DomainError> {
        let mut found = Vec::new();
        let (from, to) = (&self.from.arrangement, &self.to.arrangement);
        let mut chains = Vec::new();
        for &(before, after) in &self.tracks.pairs {
            chains.push((
                DeviceOwner::Track {
                    track_id: after.id.clone(),
                },
                device_chain(before.instrument.as_ref(), &before.effects),
                device_chain(after.instrument.as_ref(), &after.effects),
                self.track_span(Some(before), Some(after)),
            ));
        }
        let buses = &self.buses;
        for &(before, after) in &buses.pairs {
            chains.push((
                DeviceOwner::Bus {
                    bus_id: after.id.clone(),
                },
                device_chain(None, &before.effects),
                device_chain(None, &after.effects),
                self.whole(),
            ));
        }
        chains.push((
            DeviceOwner::Master,
            device_chain(None, &from.mixer.master_effects),
            device_chain(None, &to.mixer.master_effects),
            self.whole(),
        ));
        for (owner, before, after, span) in &chains {
            let pairing = Pairing::new(before, after)
                .by(|device| device.id)
                .by(|device| (device.kind, device.identifier));
            found.extend(classify(
                &pairing,
                |device| ChangeSubject::Device {
                    owner: owner.clone(),
                    device_id: (*device.id).clone(),
                    name: device.name.to_owned(),
                },
                device_fields,
                |_, _| *span,
            ));
        }
        self.record(found)
    }

    fn buses(&mut self) -> Result<(), DomainError> {
        let whole = self.whole();
        let found = classify(
            &self.buses,
            |bus| ChangeSubject::Bus {
                bus_id: bus.id.clone(),
                name: bus.name.clone(),
            },
            |from, to| modified_fields(from, to, &["id", "effects"]),
            |_, _| whole,
        );
        self.record(found)
    }

    fn sends(&mut self) -> Result<(), DomainError> {
        let (from, to) = (&self.from.arrangement.mixer, &self.to.arrangement.mixer);
        let sends = Pairing::new(&from.sends, &to.sends).by(|send| &send.id);
        let whole = self.whole();
        let mut found = classify(
            &sends,
            |send| ChangeSubject::Send {
                send_id: send.id.clone(),
            },
            |from, to| modified_fields(from, to, &["id"]),
            |_, _| whole,
        );
        let sidechains =
            Pairing::new(&from.sidechain_sends, &to.sidechain_sends).by(|send| &send.id);
        found.extend(classify(
            &sidechains,
            |send| ChangeSubject::Sidechain {
                send_id: send.id.clone(),
            },
            |from, to| modified_fields(from, to, &["id"]),
            |_, _| whole,
        ));
        self.record(found)
    }

    fn midi_clips(&mut self) -> Result<(), DomainError> {
        let (from, to) = (&self.from.arrangement, &self.to.arrangement);
        let clips = Pairing::new(&from.midi_clips, &to.midi_clips).by(|clip| &clip.id);
        let mut found = classify(
            &clips,
            |clip| ChangeSubject::MidiClip {
                track_id: self.track_id(&clip.track_id).clone(),
                clip_id: clip.id.clone(),
                name: clip.name.clone(),
            },
            |from, to| {
                let skip = [
                    "id",
                    "assetId",
                    "notes",
                    "events",
                    "instrumentControlEvents",
                    "recordingTakeId",
                ];
                let mut before = fields_of(from, &skip);
                before.insert(
                    "trackId".to_owned(),
                    Value::String(self.track_id(&from.track_id).to_string()),
                );
                changed_fields(&before, &fields_of(to, &skip))
            },
            span_of(|clip: &MidiClip| {
                (
                    clip.start_tick.0,
                    clip.start_tick.0.saturating_add(clip.duration_ticks),
                )
            }),
        );

        let mut unmatched: BTreeMap<&TrackId, (Vec<&MidiClip>, Vec<&MidiClip>)> = BTreeMap::new();
        for &clip in &clips.removed {
            unmatched
                .entry(self.track_id(&clip.track_id))
                .or_default()
                .0
                .push(clip);
        }
        for &clip in &clips.added {
            unmatched.entry(&clip.track_id).or_default().1.push(clip);
        }
        let paired = clips.pairs.iter().map(|&(from, to)| Collection {
            track_id: &to.track_id,
            from: vec![from],
            to: vec![to],
            relative: true,
        });
        let unpaired = unmatched
            .into_iter()
            .map(|(track_id, (from, to))| Collection {
                track_id,
                from,
                to,
                relative: false,
            });
        let ppq = to.timebase.ppq;
        for collection in paired.chain(unpaired) {
            found.extend(note_changes(&collection, ppq));
            found.extend(event_changes(&collection));
        }
        self.record(found)
    }

    fn audio_clips(&mut self) -> Result<(), DomainError> {
        let (from, to) = (&self.from.arrangement, &self.to.arrangement);
        let clips = Pairing::new(&from.audio_clips, &to.audio_clips).by(|clip| &clip.id);
        let span = |clip: &AudioClip, timebase: &ProjectTimebase| {
            let start = clip.start_tick.0;
            (start, audio_clip_end_tick(timebase, clip).max(start))
        };
        let found = classify(
            &clips,
            |clip| ChangeSubject::AudioClip {
                track_id: self.track_id(&clip.track_id).clone(),
                clip_id: clip.id.clone(),
                name: clip.name.clone(),
            },
            |from, to| {
                let mut before = fields_of(from, &["id"]);
                before.insert(
                    "trackId".to_owned(),
                    Value::String(self.track_id(&from.track_id).to_string()),
                );
                changed_fields(&before, &fields_of(to, &["id"]))
            },
            |before, after| {
                cover(
                    before
                        .map(|clip| span(clip, &self.from.arrangement.timebase))
                        .into_iter()
                        .chain(after.map(|clip| span(clip, &self.to.arrangement.timebase))),
                )
                .expect("a change has an item on at least one side")
            },
        );
        self.record(found)
    }

    fn automation(&mut self) -> Result<(), DomainError> {
        let (from, to) = (&self.from.arrangement, &self.to.arrangement);
        let lanes = Pairing::new(&from.automation_lanes, &to.automation_lanes).by(|lane| &lane.id);
        let found = classify(
            &lanes,
            |lane| ChangeSubject::Automation {
                lane_id: lane.id.clone(),
                target: describe_target(&lane.target),
            },
            |from, to| changed_fields(&lane_fields(from), &lane_fields(to)),
            |from, to| lane_span(from, to).unwrap_or_else(|| self.whole()),
        );
        self.record(found)
    }

    /// Arranges the changes into rows: nearby note, event, and clip changes of
    /// one track share a row, every other change has its own.
    fn groups(&self) -> Result<Vec<ChangeGroup>, DomainError> {
        let timebase = &self.to.arrangement.timebase;
        let mut by_track: BTreeMap<&TrackId, Vec<usize>> = BTreeMap::new();
        let mut groups = Vec::new();
        for (index, change) in self.changes.iter().enumerate() {
            match (&change.subject, subject_track(&change.subject)) {
                (
                    ChangeSubject::Note { .. }
                    | ChangeSubject::MidiEvent { .. }
                    | ChangeSubject::MidiClip { .. },
                    Some(track),
                ) => by_track.entry(track).or_default().push(index),
                _ => groups.push(self.group(vec![index])),
            }
        }
        for mut indices in by_track.into_values() {
            indices.sort_by_key(|&index| (self.changes[index].range.start_tick, index));
            let mut cluster = Vec::new();
            let mut cluster_end = 0;
            for index in indices {
                let range = self.changes[index].range;
                if !cluster.is_empty()
                    && range.start_tick > bar_boundary(timebase, cluster_end, true)?
                {
                    groups.push(self.group(std::mem::take(&mut cluster)));
                }
                cluster_end = if cluster.is_empty() {
                    range.end_tick
                } else {
                    cluster_end.max(range.end_tick)
                };
                cluster.push(index);
            }
            if !cluster.is_empty() {
                groups.push(self.group(cluster));
            }
        }
        let order: HashMap<&TrackId, usize> = self
            .to
            .arrangement
            .tracks
            .iter()
            .chain(self.tracks.removed.iter().copied())
            .enumerate()
            .map(|(order, track)| (&track.id, order))
            .collect();
        groups.sort_by_key(|group| {
            let rank = group
                .track_id
                .as_ref()
                .map_or(0, |id| order.get(id).map_or(usize::MAX, |&order| order + 1));
            (group.range.start_tick, rank, group.changes[0])
        });
        Ok(groups)
    }

    fn group(&self, mut indices: Vec<usize>) -> ChangeGroup {
        indices.sort_unstable();
        let changes: Vec<&Change> = indices.iter().map(|&index| &self.changes[index]).collect();
        let notes = |kind| {
            changes
                .iter()
                .filter(|change| {
                    change.kind == kind && matches!(change.subject, ChangeSubject::Note { .. })
                })
                .count()
        };
        ChangeGroup {
            track_id: subject_track(&changes[0].subject).cloned(),
            range: TickRange {
                start_tick: changes
                    .iter()
                    .map(|c| c.range.start_tick)
                    .min()
                    .unwrap_or(0),
                end_tick: changes.iter().map(|c| c.range.end_tick).max().unwrap_or(0),
            },
            notes_added: notes(ChangeKind::Added),
            notes_removed: notes(ChangeKind::Removed),
            notes_modified: notes(ChangeKind::Modified),
            changes: indices,
        }
    }
}

/// Union of the spans of the MIDI and audio clips of each track.
fn clip_extents(session: &CreativeSession) -> HashMap<&TrackId, Span> {
    let arrangement = &session.arrangement;
    let midi = arrangement.midi_clips.iter().map(|clip| {
        let start = clip.start_tick.0;
        (
            &clip.track_id,
            (start, start.saturating_add(clip.duration_ticks)),
        )
    });
    let audio = arrangement.audio_clips.iter().map(|clip| {
        let start = clip.start_tick.0;
        let end = audio_clip_end_tick(&arrangement.timebase, clip).max(start);
        (&clip.track_id, (start, end))
    });
    let mut extents: HashMap<&TrackId, Span> = HashMap::new();
    for (track_id, span) in midi.chain(audio) {
        let extent = extents.entry(track_id).or_insert(span);
        *extent = cover([*extent, span]).expect("two spans have a cover");
    }
    extents
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::arrangement::{
        AutomationInterpolation, AutomationPoint, InstrumentControlEvent, MidiEvent, MidiNote,
        MixBusKind, PanLaw, TrackMixParameter,
    };
    use crate::domain::timeline::TempoChange;
    use crate::test_support::{automation_lane_id, clip_id, device_id, track_id};

    const BAR: u64 = 3840;
    const LEAD: &str = "track:lead";

    fn diff_songs(from: &CreativeSession, to: &CreativeSession) -> SongDiff {
        super::diff_songs(from, to).unwrap()
    }

    fn note(pitch: u8, start: u64, duration: u64, velocity: u8) -> MidiNote {
        MidiNote {
            lyric: None,
            id: format!("note:{pitch}:{start}:{duration}:{velocity}"),
            note: pitch,
            start_tick: TimelineTick(start),
            duration_ticks: duration,
            velocity,
            channel: 1,
        }
    }

    fn clip(id: &str, track: &str, start: u64, duration: u64, notes: Vec<MidiNote>) -> MidiClip {
        MidiClip {
            id: clip_id(id),
            name: id.into(),
            track_id: track_id(track),
            asset_id: None,
            start_tick: TimelineTick(start),
            duration_ticks: duration,
            notes,
            events: Vec::new(),
            instrument_control_events: Vec::new(),
            muted: false,
            loop_enabled: false,
            recording_take_id: None,
        }
    }

    /// A session with one Instrument Track and an empty clip of four bars.
    fn session() -> CreativeSession {
        let mut session = CreativeSession::new(1);
        let arrangement = &mut session.arrangement;
        arrangement
            .tracks
            .push(Track::instrument(track_id(LEAD), "Lead".into()));
        arrangement
            .midi_clips
            .push(clip("clip:lead", LEAD, 0, 4 * BAR, Vec::new()));
        session
    }

    fn with_notes(notes: Vec<MidiNote>) -> CreativeSession {
        let mut session = session();
        session.arrangement.midi_clips[0].notes = notes;
        session
    }

    fn bus(id: &str, gain_db: f64) -> MixBus {
        MixBus {
            id: id.into(),
            name: id.into(),
            kind: MixBusKind::Return,
            gain_db,
            pan: 0.0,
            pan_law: PanLaw::default(),
            effects: Vec::new(),
        }
    }

    fn field_names(change: &Change) -> Vec<&str> {
        change
            .fields
            .iter()
            .map(|field| field.field.as_str())
            .collect()
    }

    fn note_changes_of(diff: &SongDiff) -> Vec<&Change> {
        let notes = |change: &&Change| matches!(change.subject, ChangeSubject::Note { .. });
        diff.changes.iter().filter(notes).collect()
    }

    fn assert_bar_aligned(diff: &SongDiff) {
        let ranges = diff
            .changes
            .iter()
            .map(|change| change.range)
            .chain(diff.groups.iter().map(|group| group.range));
        for range in ranges {
            assert!(range.start_tick < range.end_tick, "{range:?}");
            assert_eq!(range.start_tick % BAR, 0, "{range:?}");
            assert_eq!(range.end_tick % BAR, 0, "{range:?}");
        }
    }

    /// Identifies subjects so that an added one can be compared with the removed one.
    fn subjects(diff: &SongDiff, kind: ChangeKind) -> Vec<String> {
        let mut subjects: Vec<String> = diff
            .changes
            .iter()
            .filter(|change| change.kind == kind)
            .map(|change| match &change.subject {
                ChangeSubject::Note {
                    track_id,
                    before,
                    after,
                } => format!("note {track_id} {:?}", before.or(*after)),
                other => format!("{other:?}"),
            })
            .collect();
        subjects.sort();
        subjects
    }

    #[test]
    fn identical_songs_have_no_changes() {
        // Arrange
        let mut song = with_notes(vec![note(60, 0, 480, 100)]);
        song.project_name = Some("Song".into());
        song.arrangement.mixer.buses.push(bus("bus:reverb", -6.0));
        song.arrangement.automation_lanes.push(AutomationLane {
            id: automation_lane_id("lane:gain"),
            target: AutomationTarget::MasterGain,
            interpolation: AutomationInterpolation::Linear,
            points: vec![AutomationPoint {
                id: "point:1".into(),
                tick: TimelineTick(0),
                value: -3.0,
            }],
        });

        // Act
        let diff = diff_songs(&song, &song.clone());

        // Assert
        assert_eq!(diff.changes, []);
        assert_eq!(diff.groups, []);
    }

    #[test]
    fn notes_are_paired_stage_by_stage() {
        // Arrange
        let original = note(60, 0, 480, 100);
        let cases = [
            // velocity only
            (
                vec![original.clone()],
                vec![note(60, 0, 480, 90)],
                vec![(ChangeKind::Modified, vec!["velocity"])],
            ),
            // pitch only
            (
                vec![original.clone()],
                vec![note(62, 0, 480, 100)],
                vec![(ChangeKind::Modified, vec!["pitch"])],
            ),
            // duration only
            (
                vec![original.clone()],
                vec![note(60, 0, 240, 100)],
                vec![(ChangeKind::Modified, vec!["durationTicks"])],
            ),
            // position only, within a beat
            (
                vec![original.clone()],
                vec![note(60, 960, 480, 100)],
                vec![(ChangeKind::Modified, vec!["startTick"])],
            ),
            // position moved by more than a beat
            (
                vec![original.clone()],
                vec![note(60, 961, 480, 100)],
                vec![(ChangeKind::Removed, vec![]), (ChangeKind::Added, vec![])],
            ),
            (
                vec![original.clone()],
                vec![],
                vec![(ChangeKind::Removed, vec![])],
            ),
            (
                vec![],
                vec![original.clone()],
                vec![(ChangeKind::Added, vec![])],
            ),
            // an identical note is paired before a similar one
            (
                vec![original.clone(), note(60, 0, 480, 90)],
                vec![note(60, 0, 480, 90)],
                vec![(ChangeKind::Removed, vec![])],
            ),
        ];

        for (from, to, expected) in cases {
            // Act
            let diff = diff_songs(&with_notes(from), &with_notes(to));

            // Assert
            let changes: Vec<_> = note_changes_of(&diff)
                .into_iter()
                .map(|change| (change.kind, field_names(change)))
                .collect();
            assert_eq!(changes, expected);
        }
    }

    #[test]
    fn a_note_pairs_with_the_closest_candidate() {
        // Arrange
        let from = with_notes(vec![note(60, 0, 480, 100), note(72, 3840, 480, 100)]);
        let to = with_notes(vec![
            note(62, 0, 480, 100),
            note(59, 0, 480, 100),
            note(72, 3840 + 960, 480, 100),
            note(72, 3840 - 480, 480, 100),
        ]);

        // Act
        let diff = diff_songs(&from, &to);

        // Assert
        let moved: Vec<_> = note_changes_of(&diff)
            .into_iter()
            .filter_map(|change| match &change.subject {
                ChangeSubject::Note {
                    before: Some(before),
                    after: Some(after),
                    ..
                } => Some((
                    before.pitch,
                    before.start_tick,
                    after.pitch,
                    after.start_tick,
                )),
                _ => None,
            })
            .collect();
        assert_eq!(moved, [(60, 0, 59, 0), (72, 3840, 72, 3360)]);
    }

    #[test]
    fn moving_a_clip_changes_the_clip_but_not_its_notes() {
        // Arrange
        let from = with_notes(vec![note(60, 0, 480, 100), note(64, 960, 480, 100)]);
        let mut to = from.clone();
        to.arrangement.midi_clips[0].start_tick = TimelineTick(BAR);

        // Act
        let diff = diff_songs(&from, &to);

        // Assert
        assert_eq!(diff.changes.len(), 1);
        assert_eq!(
            diff.changes[0].subject,
            ChangeSubject::MidiClip {
                track_id: track_id(LEAD),
                clip_id: clip_id("clip:lead"),
                name: "clip:lead".into(),
            }
        );
        assert_eq!(field_names(&diff.changes[0]), ["startTick"]);
    }

    #[test]
    fn a_note_that_keeps_its_absolute_position_is_not_modified() {
        // Arrange
        let from = with_notes(vec![note(60, 960, 480, 100)]);
        let mut to = with_notes(vec![note(60, 0, 480, 100)]);
        to.arrangement.midi_clips[0].start_tick = TimelineTick(960);

        // Act
        let diff = diff_songs(&from, &to);

        // Assert
        assert!(note_changes_of(&diff).is_empty());
        assert_eq!(diff.changes.len(), 1);
        assert_eq!(field_names(&diff.changes[0]), ["startTick"]);
    }

    #[test]
    fn notes_of_clips_with_different_ids_are_compared_by_absolute_position() {
        // Arrange
        let mut from = session();
        from.arrangement.midi_clips =
            vec![clip("clip:a", LEAD, 0, BAR, vec![note(60, 960, 480, 100)])];
        let mut to = session();
        to.arrangement.midi_clips =
            vec![clip("clip:b", LEAD, 960, BAR, vec![note(60, 0, 480, 90)])];

        // Act
        let diff = diff_songs(&from, &to);

        // Assert
        let notes = note_changes_of(&diff);
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].kind, ChangeKind::Modified);
        assert_eq!(field_names(notes[0]), ["velocity"]);
        let value = NoteValue {
            start_tick: 960,
            duration_ticks: 480,
            pitch: 60,
            velocity: 100,
            channel: 1,
        };
        assert_eq!(
            notes[0].subject,
            ChangeSubject::Note {
                track_id: track_id(LEAD),
                before: Some(value),
                after: Some(NoteValue {
                    velocity: 90,
                    ..value
                }),
            }
        );
    }

    #[test]
    fn events_are_matched_by_all_their_items() {
        // Arrange
        let from = session();
        let mut to = session();
        let target = &mut to.arrangement.midi_clips[0];
        target.events.push(MidiEvent {
            id: "event:1".into(),
            kind: MidiEventKind::ControlChange,
            tick: TimelineTick(480),
            channel: 1,
            data1: 64,
            data2: 127,
        });
        target
            .instrument_control_events
            .push(InstrumentControlEvent {
                id: "control:1".into(),
                tick: TimelineTick(960),
                source_order: 0,
                kind: InstrumentControlEventKind::SustainPedal { down: true },
            });

        // Act
        let diff = diff_songs(&from, &to);

        // Assert
        let subjects: Vec<_> = diff
            .changes
            .iter()
            .map(|change| (change.kind, &change.subject))
            .collect();
        let event = |tick, name: &str| ChangeSubject::MidiEvent {
            track_id: track_id(LEAD),
            tick,
            event: name.into(),
        };
        assert_eq!(
            subjects,
            [
                (ChangeKind::Added, &event(480, "controlChange")),
                (ChangeKind::Added, &event(960, "sustainPedal")),
            ]
        );
    }

    #[test]
    fn songs_with_different_ppq_are_compared_at_the_ppq_of_the_new_song() {
        // Arrange
        let mut from = session();
        from.arrangement.timebase.ppq = 480;
        from.arrangement.midi_clips = vec![clip(
            "clip:lead",
            LEAD,
            0,
            8 * 960,
            vec![note(60, 240, 240, 100)],
        )];
        let to = with_notes(vec![note(60, 480, 480, 90)]);

        // Act
        let diff = diff_songs(&from, &to);

        // Assert
        assert_eq!(diff.ppq, 960);
        let timebase = diff
            .changes
            .iter()
            .find(|change| change.subject == ChangeSubject::Timebase);
        assert_eq!(timebase.map(field_names), Some(vec!["ppq"]));
        let notes = note_changes_of(&diff);
        assert_eq!(notes.len(), 1);
        assert_eq!(field_names(notes[0]), ["velocity"]);
        assert!(matches!(
            notes[0].subject,
            ChangeSubject::Note {
                before: Some(NoteValue {
                    start_tick: 480,
                    ..
                }),
                ..
            }
        ));
    }

    #[test]
    fn tracks_with_new_ids_pair_by_name_and_kind() {
        // Arrange
        let from = with_notes(vec![note(60, 0, 480, 100)]);
        let mut to = from.clone();
        to.arrangement.tracks[0].id = track_id("track:renamed");
        to.arrangement.tracks[0].gain_db = -6.0;
        to.arrangement.midi_clips[0].track_id = track_id("track:renamed");

        // Act
        let diff = diff_songs(&from, &to);

        // Assert
        assert_eq!(diff.changes.len(), 1);
        assert_eq!(
            diff.changes[0].subject,
            ChangeSubject::Track {
                track_id: track_id("track:renamed"),
                name: "Lead".into(),
            }
        );
        assert_eq!(diff.changes[0].kind, ChangeKind::Modified);
        assert_eq!(field_names(&diff.changes[0]), ["gainDb"]);
    }

    #[test]
    fn devices_pair_by_plugin_path_and_report_a_state_change_without_contents() {
        // Arrange
        let effect = |id: &str, state: Option<&str>| {
            let mut effect =
                EffectDevice::new(device_id(id), "Delay".into(), "C:/Delay.vst3".into()).unwrap();
            effect.as_vst3_mut().unwrap().state_data = state.map(Into::into);
            effect
        };
        let mut from = session();
        from.arrangement.tracks[0].effects = vec![effect("device:old", Some("a"))];
        let mut to = session();
        to.arrangement.tracks[0].effects = vec![effect("device:new", Some("b"))];

        // Act
        let diff = diff_songs(&from, &to);

        // Assert
        assert_eq!(diff.changes.len(), 1);
        let change = &diff.changes[0];
        assert_eq!(
            change.subject,
            ChangeSubject::Device {
                owner: DeviceOwner::Track {
                    track_id: track_id(LEAD)
                },
                device_id: device_id("device:new"),
                name: "Delay".into(),
            }
        );
        assert_eq!(
            change.fields,
            [FieldChange {
                field: "state".into(),
                before: None,
                after: None,
            }]
        );

        let utility = |gain_db: f64| {
            let mut effect = EffectDevice::internal(
                device_id("device:util"),
                "Utility".into(),
                crate::InternalEffect::new(crate::InternalEffectType::Utility),
            )
            .unwrap();
            effect
                .as_internal_mut()
                .unwrap()
                .params
                .insert("gain_db".into(), crate::InternalParamValue::Number(gain_db));
            effect
        };
        let mut native_from = session();
        native_from.arrangement.tracks[0].effects = vec![utility(0.0)];
        let mut native_to = session();
        native_to.arrangement.tracks[0].effects = vec![utility(-3.0)];
        let native_diff = diff_songs(&native_from, &native_to);
        assert_eq!(native_diff.changes.len(), 1);
        assert_eq!(field_names(&native_diff.changes[0]), ["parameters"]);
    }

    #[test]
    fn ranges_are_aligned_to_bars() {
        // Arrange
        let from = with_notes(vec![note(60, 4000, 100, 100)]);
        let to = with_notes(vec![note(60, 4000, 100, 90)]);
        let mut renamed = CreativeSession::new(1);
        renamed.project_name = Some("Song".into());
        let shortened = session();
        let mut longer = session();
        longer.arrangement.midi_clips[0].duration_ticks = 8 * BAR;
        longer.arrangement.midi_clips[0].notes = vec![note(60, 6 * BAR + 10, 20, 100)];

        // Act
        let in_a_bar = diff_songs(&from, &to);
        let empty_song = diff_songs(&CreativeSession::new(1), &renamed);
        let after_the_end = diff_songs(&longer, &shortened);

        // Assert
        let range = |diff: &SongDiff| {
            (
                diff.changes[0].range.start_tick,
                diff.changes[0].range.end_tick,
            )
        };
        assert_eq!(range(&in_a_bar), (BAR, 2 * BAR));
        assert_eq!(range(&empty_song), (0, BAR));
        let removed_note = after_the_end
            .changes
            .iter()
            .find(|change| matches!(change.subject, ChangeSubject::Note { .. }))
            .unwrap();
        assert_eq!(
            (removed_note.range.start_tick, removed_note.range.end_tick),
            (6 * BAR, 7 * BAR)
        );
        for diff in [&in_a_bar, &empty_song, &after_the_end] {
            assert_bar_aligned(diff);
        }
    }

    #[test]
    fn a_tempo_change_lasts_until_the_next_change_or_the_end() {
        // Arrange
        let tempo = |tick, bpm| TempoChange { tick, bpm };
        let meter = |tick, numerator, denominator| crate::domain::timeline::TimeSignatureChange {
            tick,
            numerator,
            denominator,
        };
        let mut from = session();
        from.arrangement.timebase.tempo_changes = vec![tempo(0, 120.0)];
        from.arrangement.timebase.time_signature_changes =
            vec![meter(0, 4, 4), meter(3 * BAR, 4, 4)];
        let mut to = from.clone();
        to.arrangement.timebase.tempo_changes = vec![tempo(0, 120.0), tempo(2 * BAR, 124.0)];
        let mut from_with_later = from.clone();
        from_with_later
            .arrangement
            .timebase
            .tempo_changes
            .push(tempo(3 * BAR, 130.0));
        let mut to_with_later = to.clone();
        to_with_later
            .arrangement
            .timebase
            .tempo_changes
            .push(tempo(3 * BAR, 130.0));

        // Act
        let until_the_end = diff_songs(&from, &to);
        let until_the_next = diff_songs(&from_with_later, &to_with_later);

        // Assert
        assert_eq!(until_the_end.changes[0].subject, ChangeSubject::Timebase);
        assert_eq!(
            until_the_end.changes[0].range,
            TickRange {
                start_tick: 2 * BAR,
                end_tick: 4 * BAR
            }
        );
        assert_eq!(
            until_the_next.changes[0].range,
            TickRange {
                start_tick: 2 * BAR,
                end_tick: 3 * BAR
            }
        );
    }

    #[test]
    fn a_mixer_change_covers_the_whole_song() {
        // Arrange
        let mut from = session();
        from.arrangement.mixer.buses.push(bus("bus:reverb", -6.0));
        let mut to = session();
        to.arrangement.mixer.buses.push(bus("bus:reverb", -3.0));

        // Act
        let diff = diff_songs(&from, &to);

        // Assert
        assert_eq!(diff.changes.len(), 1);
        assert_eq!(field_names(&diff.changes[0]), ["gainDb"]);
        assert_eq!(
            diff.changes[0].range,
            TickRange {
                start_tick: 0,
                end_tick: 4 * BAR
            }
        );
    }

    #[test]
    fn automation_changes_last_until_the_next_point() {
        // Arrange
        let point = |tick: u64, value: f64| AutomationPoint {
            id: format!("point:{tick}"),
            tick: TimelineTick(tick),
            value,
        };
        let lane = |middle: f64| AutomationLane {
            id: automation_lane_id("lane:volume"),
            target: AutomationTarget::TrackMix {
                track_id: track_id(LEAD),
                parameter: TrackMixParameter::Volume,
            },
            interpolation: AutomationInterpolation::Linear,
            points: vec![point(0, -6.0), point(BAR, middle), point(2 * BAR, 0.0)],
        };
        let mut from = session();
        from.arrangement.automation_lanes = vec![lane(-3.0)];
        let mut to = session();
        to.arrangement.automation_lanes = vec![lane(-4.0)];

        // Act
        let diff = diff_songs(&from, &to);

        // Assert
        assert_eq!(diff.changes.len(), 1);
        assert_eq!(
            diff.changes[0].subject,
            ChangeSubject::Automation {
                lane_id: automation_lane_id("lane:volume"),
                target: format!("trackMix/{LEAD}/volume"),
            }
        );
        assert_eq!(field_names(&diff.changes[0]), ["points"]);
        assert_eq!(
            diff.changes[0].range,
            TickRange {
                start_tick: BAR,
                end_tick: 2 * BAR
            }
        );
    }

    #[test]
    fn added_subjects_are_the_removed_subjects_of_the_reverse_diff() {
        // Arrange
        let from = with_notes(vec![note(60, 0, 480, 100)]);
        let mut to = from.clone();
        to.arrangement.mixer.buses.push(bus("bus:reverb", -6.0));
        to.arrangement
            .tracks
            .push(Track::instrument(track_id("track:bass"), "Bass".into()));
        to.arrangement.midi_clips.push(clip(
            "clip:bass",
            "track:bass",
            BAR,
            BAR,
            vec![note(36, 10, 480, 100)],
        ));

        // Act
        let forward = diff_songs(&from, &to);
        let backward = diff_songs(&to, &from);

        // Assert
        let added = subjects(&forward, ChangeKind::Added);
        assert_eq!(added.len(), 4);
        assert_eq!(added, subjects(&backward, ChangeKind::Removed));
        assert_eq!(
            subjects(&forward, ChangeKind::Removed),
            subjects(&backward, ChangeKind::Added)
        );
    }

    #[test]
    fn nearby_changes_of_a_track_share_a_group() {
        // Arrange
        let notes = |velocity| {
            vec![
                note(60, 0, 480, velocity),
                note(60, 2 * BAR, 480, velocity),
                note(60, 5 * BAR, 480, velocity),
            ]
        };
        let mut from = with_notes(notes(100));
        from.arrangement.midi_clips[0].duration_ticks = 8 * BAR;
        from.arrangement.mixer.buses.push(bus("bus:reverb", -6.0));
        let mut to = with_notes(notes(90));
        to.arrangement.midi_clips[0].duration_ticks = 8 * BAR;
        to.arrangement.midi_clips[0].notes.pop();
        to.arrangement.mixer.buses.push(bus("bus:reverb", -3.0));

        // Act
        let diff = diff_songs(&from, &to);

        // Assert
        let groups: Vec<_> = diff
            .groups
            .iter()
            .map(|group| {
                (
                    group.track_id.as_ref().map(TrackId::as_str),
                    (group.range.start_tick, group.range.end_tick),
                    (group.notes_added, group.notes_removed, group.notes_modified),
                    group.changes.len(),
                )
            })
            .collect();
        assert_eq!(
            groups,
            [
                (None, (0, 8 * BAR), (0, 0, 0), 1),
                (Some(LEAD), (0, 3 * BAR), (0, 0, 2), 2),
                (Some(LEAD), (5 * BAR, 6 * BAR), (0, 1, 0), 1),
            ]
        );
        assert_bar_aligned(&diff);
    }

    #[test]
    fn the_entire_arrangement_ends_at_the_last_clip_or_the_mixdown_end() {
        // Arrange
        let mut song = session();
        let clip_end = song.arrangement.midi_clips[0].duration_ticks;

        // Act
        let with_clip_only = entire_arrangement_end_tick(&song);
        song.settings.mixdown.musical_end_tick = clip_end + 100;
        let with_mixdown_end = entire_arrangement_end_tick(&song);

        // Assert
        assert_eq!(with_clip_only, clip_end);
        assert_eq!(with_mixdown_end, clip_end + 100);
    }
}
