//! Lightweight, deterministic projections for agent-oriented session reads.

use crate::application::{MusicalHarmonyEventView, MusicalRegionView};
use crate::domain::ids::{ClipId, DeviceId, TrackId};
use crate::domain::{
    AssetId, AudioClip, AutomationLane, EffectDevice, MidiClip, MusicalPosition, ProjectTimebase,
    TimelineTick, TrackInstrument, TrackInstrumentSource, TrackKind,
};
use crate::{
    ApplicationError, AudioInputRoute, CanonicalState, HistoryState, MidiInputRoute,
    MonitoringState,
};
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;

/// Optional scope applied to a session inspection.
#[derive(Clone, Debug, Deserialize, Serialize, ts_rs::TS, schemars::JsonSchema)]
#[ts(optional_fields = nullable)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SessionInspectionQuery {
    /// Inclusive start of the requested musical range.
    pub start: Option<MusicalPosition>,
    /// Exclusive end of the requested musical range.
    pub end: Option<MusicalPosition>,
    /// Track to inspect exclusively, when supplied.
    pub track_id: Option<TrackId>,
}

/// The lightweight session projection returned to an agent.
#[derive(Clone, Debug, Deserialize, Serialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
pub struct SessionInspection {
    pub project: ProjectInspection,
    pub selection: InspectionSelection,
    pub counts: InspectionCounts,
    pub history: HistoryState,
    pub regions: Vec<MusicalRegionView>,
    pub harmony_events: Vec<MusicalHarmonyEventView>,
    pub markers: Vec<MusicalMarkerView>,
    pub tracks: Vec<TrackInspection>,
}

/// Project-wide settings and extent represented in musical coordinates.
#[derive(Clone, Debug, Deserialize, Serialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
pub struct ProjectInspection {
    pub project_name: Option<String>,
    pub bpm: f64,
    pub ppq: u32,
    pub time_signature_numerator: u8,
    pub time_signature_denominator: u8,
    pub content_end: Option<MusicalPosition>,
    pub master_db: f64,
    pub metronome_enabled: bool,
    pub count_in_beats: u8,
    pub loop_range: MusicalRangeInspection,
    pub punch_range: MusicalRangeInspection,
}

/// The scope used to produce an inspection.
#[derive(Clone, Debug, Deserialize, Serialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
pub struct InspectionSelection {
    pub start: Option<MusicalPosition>,
    pub end: Option<MusicalPosition>,
    pub track_id: Option<TrackId>,
}

/// A musical range with an explicit enabled state.
#[derive(Clone, Debug, Deserialize, Serialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
pub struct MusicalRangeInspection {
    pub enabled: bool,
    pub start: Option<MusicalPosition>,
    pub end: Option<MusicalPosition>,
}

/// Aggregate counts for the current inspection scope.
#[derive(Clone, Debug, Default, Deserialize, Serialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
pub struct InspectionCounts {
    pub tracks: usize,
    pub audio_clips: usize,
    pub midi_clips: usize,
    pub midi_notes: usize,
    pub midi_events: usize,
    pub regions: usize,
    pub harmony_events: usize,
    pub markers: usize,
    pub automation_lanes: usize,
    pub automation_points: usize,
}

/// Lightweight projection of one Track and its arrangement activity.
#[derive(Clone, Debug, Deserialize, Serialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
pub struct TrackInspection {
    pub id: TrackId,
    pub name: String,
    pub kind: TrackKind,
    pub gain_db: f64,
    pub pan: f64,
    pub muted: bool,
    pub solo: bool,
    pub armed: bool,
    pub monitoring: MonitoringState,
    pub audio_input: Option<AudioInputRoute>,
    pub midi_input: MidiInputRoute,
    pub instrument: Option<InstrumentInspection>,
    pub effects: Vec<EffectInspection>,
    pub audio_clip_count: usize,
    pub midi_clip_count: usize,
    pub midi_note_count: usize,
    pub midi_event_count: usize,
    pub automation_lane_count: usize,
    pub automation_point_count: usize,
    pub clips: Vec<ClipInspection>,
}

/// Device metadata safe to expose in a lightweight inspection.
#[derive(Clone, Debug, Deserialize, Serialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
pub struct EffectInspection {
    pub id: DeviceId,
    pub name: String,
    pub bypassed: bool,
    pub disabled_placeholder: bool,
}

/// Lightweight metadata for an Instrument Track assignment.
#[derive(Clone, Debug, Deserialize, Serialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
pub struct InstrumentInspection {
    pub id: DeviceId,
    pub name: String,
    pub bypassed: bool,
    pub source: InstrumentSourceKind,
}

/// The implementation family of an Instrument Track assignment.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, ts_rs::TS)]
#[serde(rename_all = "lowercase")]
pub enum InstrumentSourceKind {
    Internal,
    Vst3,
}

/// A musical marker projection.
#[derive(Clone, Debug, Deserialize, Serialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
pub struct MusicalMarkerView {
    pub id: String,
    pub name: String,
    pub position: MusicalPosition,
}

/// A lightweight, tagged clip projection.
#[derive(Clone, Debug, Deserialize, Serialize, ts_rs::TS)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ClipInspection {
    Audio {
        id: ClipId,
        name: String,
        track_id: TrackId,
        start: MusicalPosition,
        end: MusicalPosition,
        muted: bool,
        loop_enabled: bool,
        asset_id: AssetId,
    },
    Midi {
        id: ClipId,
        name: String,
        track_id: TrackId,
        start: MusicalPosition,
        end: MusicalPosition,
        muted: bool,
        loop_enabled: bool,
        note_count: usize,
        event_count: usize,
    },
}

#[derive(Clone, Copy)]
struct SelectionTicks {
    start: u64,
    end: u64,
}

/// Builds an inspection from one already-captured canonical state.
///
/// # Errors
///
/// Returns an error when the requested range is incomplete or invalid, when a
/// musical coordinate cannot be represented by the session timebase, or when
/// the requested Track does not exist.
pub fn inspect_canonical_state(
    canonical: &CanonicalState,
    query: SessionInspectionQuery,
) -> Result<SessionInspection, ApplicationError> {
    let arrangement = &canonical.session.arrangement;
    let timebase = arrangement.timebase.clone();
    let selection_ticks = resolve_selection_ticks(&timebase, &query)?;
    if let Some(track_id) = query.track_id.as_ref()
        && !arrangement.tracks.iter().any(|track| track.id == *track_id)
    {
        return Err(ApplicationError::InvalidCommand(format!(
            "track is not registered: {track_id}"
        )));
    }

    let mut regions = arrangement
        .regions
        .iter()
        .filter(|region| includes_range(selection_ticks, region.start_tick.0, region.end_tick.0))
        .map(|region| {
            Ok(MusicalRegionView {
                id: region.id.clone(),
                name: region.name.clone(),
                start: timebase.tick_to_musical_position(region.start_tick)?,
                end: timebase.tick_to_musical_position(region.end_tick)?,
            })
        })
        .collect::<Result<Vec<_>, ApplicationError>>()?;
    regions.sort_by(|left, right| {
        compare_positions(left.start, right.start)
            .then_with(|| compare_positions(left.end, right.end))
            .then_with(|| left.id.cmp(&right.id))
    });

    let mut harmony_events = arrangement
        .harmony_events
        .iter()
        .filter(|event| includes_range(selection_ticks, event.start_tick.0, event.end_tick.0))
        .map(|event| {
            Ok(MusicalHarmonyEventView {
                id: event.id.clone(),
                start: timebase.tick_to_musical_position(event.start_tick)?,
                end: timebase.tick_to_musical_position(event.end_tick)?,
                chord: event.chord.clone(),
            })
        })
        .collect::<Result<Vec<_>, ApplicationError>>()?;
    harmony_events.sort_by(|left, right| {
        compare_positions(left.start, right.start)
            .then_with(|| compare_positions(left.end, right.end))
            .then_with(|| left.id.cmp(&right.id))
    });

    let work = &canonical.work;
    let mut markers = work
        .markers
        .iter()
        .filter(|marker| includes_point(selection_ticks, marker.tick))
        .map(|marker| {
            Ok(MusicalMarkerView {
                id: marker.id.clone(),
                name: marker.name.clone(),
                position: timebase.tick_to_musical_position(TimelineTick(marker.tick))?,
            })
        })
        .collect::<Result<Vec<_>, ApplicationError>>()?;
    markers.sort_by(|left, right| {
        compare_positions(left.position, right.position).then_with(|| left.id.cmp(&right.id))
    });

    let tracks = arrangement
        .tracks
        .iter()
        .filter(|track| query.track_id.as_ref().is_none_or(|id| track.id == *id))
        .map(|track| {
            inspect_track(
                arrangement,
                track,
                work.track(&track.id),
                &timebase,
                selection_ticks,
            )
        })
        .collect::<Result<Vec<_>, ApplicationError>>()?;

    let automation = automation_counts(
        arrangement.automation_lanes.iter().filter(|lane| {
            query.track_id.as_ref().is_none_or(|id| {
                arrangement.tracks.iter().any(|track| {
                    track.id == *id
                        && lane.target.is_on_track(
                            track,
                            &arrangement.mixer.sends,
                            &arrangement.mixer.sidechain_sends,
                        )
                })
            })
        }),
        selection_ticks,
    );
    let counts = InspectionCounts {
        tracks: tracks.len(),
        audio_clips: tracks.iter().map(|track| track.audio_clip_count).sum(),
        midi_clips: tracks.iter().map(|track| track.midi_clip_count).sum(),
        midi_notes: tracks.iter().map(|track| track.midi_note_count).sum(),
        midi_events: tracks.iter().map(|track| track.midi_event_count).sum(),
        regions: regions.len(),
        harmony_events: harmony_events.len(),
        markers: markers.len(),
        automation_lanes: automation.0,
        automation_points: automation.1,
    };

    Ok(SessionInspection {
        project: ProjectInspection {
            project_name: canonical.session.project_name.clone(),
            bpm: timebase.tempo_changes[0].bpm,
            ppq: timebase.ppq,
            time_signature_numerator: timebase.time_signature_changes[0].numerator,
            time_signature_denominator: timebase.time_signature_changes[0].denominator,
            content_end: content_end(arrangement, work, &timebase)?,
            master_db: canonical.session.settings.master_db,
            metronome_enabled: work.metronome_enabled,
            count_in_beats: work.count_in_beats,
            loop_range: musical_loop_range(work.loop_range, &timebase)?,
            punch_range: match work.punch_range {
                Some(range) => musical_range(true, range.start_tick, range.end_tick, &timebase)?,
                None => empty_range(),
            },
        },
        selection: InspectionSelection {
            start: query.start,
            end: query.end,
            track_id: query.track_id,
        },
        counts,
        history: canonical.history.clone(),
        regions,
        harmony_events,
        markers,
        tracks,
    })
}

fn resolve_selection_ticks(
    timebase: &ProjectTimebase,
    query: &SessionInspectionQuery,
) -> Result<Option<SelectionTicks>, ApplicationError> {
    match (query.start, query.end) {
        (None, None) => Ok(None),
        (Some(_), None) | (None, Some(_)) => Err(ApplicationError::InvalidCommand(
            "inspection range requires both start and end".into(),
        )),
        (Some(start), Some(end)) => {
            let start = timebase.musical_position_to_tick(start)?.0;
            let end = timebase.musical_position_to_tick(end)?.0;
            if end <= start {
                return Err(ApplicationError::InvalidCommand(
                    "inspection range end must be after start".into(),
                ));
            }
            Ok(Some(SelectionTicks { start, end }))
        }
    }
}

fn content_end(
    arrangement: &crate::Arrangement,
    work: &crate::WorkState,
    timebase: &ProjectTimebase,
) -> Result<Option<MusicalPosition>, ApplicationError> {
    let mut end = None;
    for clip in &arrangement.audio_clips {
        let duration = timebase.duration_to_ticks(clip.start_tick, clip.timeline_duration);
        update_max(&mut end, clip.start_tick.0.saturating_add(duration));
    }
    for clip in &arrangement.midi_clips {
        update_max(
            &mut end,
            clip.start_tick.0.saturating_add(clip.duration_ticks),
        );
    }
    for region in &arrangement.regions {
        update_max(&mut end, region.end_tick.0);
    }
    for event in &arrangement.harmony_events {
        update_max(&mut end, event.end_tick.0);
    }
    for marker in &work.markers {
        update_max(&mut end, marker.tick);
    }
    for lane in &arrangement.automation_lanes {
        for point in &lane.points {
            update_max(&mut end, point.tick.0);
        }
    }
    end.map(|tick| timebase.tick_to_musical_position(TimelineTick(tick)))
        .transpose()
        .map_err(Into::into)
}

fn update_max(current: &mut Option<u64>, candidate: u64) {
    *current = Some(current.map_or(candidate, |value| value.max(candidate)));
}

fn musical_loop_range(
    range: crate::TimelineLoopRange,
    timebase: &ProjectTimebase,
) -> Result<MusicalRangeInspection, ApplicationError> {
    musical_range(range.enabled, range.start_tick, range.end_tick, timebase)
}

fn musical_range(
    enabled: bool,
    start_tick: TimelineTick,
    end_tick: TimelineTick,
    timebase: &ProjectTimebase,
) -> Result<MusicalRangeInspection, ApplicationError> {
    Ok(MusicalRangeInspection {
        enabled,
        start: Some(timebase.tick_to_musical_position(start_tick)?),
        end: Some(timebase.tick_to_musical_position(end_tick)?),
    })
}

fn empty_range() -> MusicalRangeInspection {
    MusicalRangeInspection {
        enabled: false,
        start: None,
        end: None,
    }
}

fn inspect_track(
    arrangement: &crate::Arrangement,
    track: &crate::Track,
    work: crate::TrackWork,
    timebase: &ProjectTimebase,
    selection: Option<SelectionTicks>,
) -> Result<TrackInspection, ApplicationError> {
    let mut clips = arrangement
        .audio_clips
        .iter()
        .filter(|clip| clip.track_id == track.id)
        .map(|clip| inspect_audio_clip(clip, timebase, selection))
        .collect::<Result<Vec<_>, ApplicationError>>()?
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();
    clips.extend(
        arrangement
            .midi_clips
            .iter()
            .filter(|clip| clip.track_id == track.id)
            .map(|clip| inspect_midi_clip(clip, timebase, selection))
            .collect::<Result<Vec<_>, ApplicationError>>()?
            .into_iter()
            .flatten(),
    );
    clips.sort_by(|left, right| {
        let (left_position, left_id) = clip_sort_key(left);
        let (right_position, right_id) = clip_sort_key(right);
        compare_positions(left_position, right_position).then_with(|| left_id.cmp(right_id))
    });

    let audio_clip_count = clips
        .iter()
        .filter(|clip| matches!(clip, ClipInspection::Audio { .. }))
        .count();
    let midi_clip_count = clips.len().saturating_sub(audio_clip_count);
    let (midi_note_count, midi_event_count) = clips.iter().fold((0, 0), |counts, clip| {
        if let ClipInspection::Midi {
            note_count,
            event_count,
            ..
        } = clip
        {
            (counts.0 + note_count, counts.1 + event_count)
        } else {
            counts
        }
    });
    let automation = automation_counts(
        arrangement.automation_lanes.iter().filter(|lane| {
            lane.target.is_on_track(
                track,
                &arrangement.mixer.sends,
                &arrangement.mixer.sidechain_sends,
            )
        }),
        selection,
    );

    Ok(TrackInspection {
        id: track.id.clone(),
        name: track.name.clone(),
        kind: track.kind,
        gain_db: track.gain_db,
        pan: track.pan,
        muted: work.muted,
        solo: work.solo,
        armed: work.armed,
        monitoring: work.monitoring,
        audio_input: work.audio_input,
        midi_input: work.midi_input,
        instrument: track
            .instrument
            .as_ref()
            .map(InstrumentInspection::from_instrument),
        effects: track
            .effects
            .iter()
            .map(EffectInspection::from_device)
            .collect(),
        audio_clip_count,
        midi_clip_count,
        midi_note_count,
        midi_event_count,
        automation_lane_count: automation.0,
        automation_point_count: automation.1,
        clips,
    })
}

fn automation_counts<'a>(
    lanes: impl Iterator<Item = &'a AutomationLane>,
    selection: Option<SelectionTicks>,
) -> (usize, usize) {
    lanes.fold((0, 0), |(lane_count, point_count), lane| {
        let points = lane
            .points
            .iter()
            .filter(|point| includes_point(selection, point.tick.0))
            .count();
        (lane_count + 1, point_count + points)
    })
}

impl EffectInspection {
    fn from_device(device: &EffectDevice) -> Self {
        Self {
            id: device.id.clone(),
            name: device.name.clone(),
            bypassed: device.bypassed,
            disabled_placeholder: device
                .as_vst3()
                .is_some_and(|plugin| plugin.disabled_placeholder),
        }
    }
}

impl InstrumentInspection {
    fn from_instrument(instrument: &TrackInstrument) -> Self {
        Self {
            id: instrument.id.clone(),
            name: instrument.name.clone(),
            bypassed: instrument.bypassed,
            source: match &instrument.source {
                TrackInstrumentSource::Internal { .. } => InstrumentSourceKind::Internal,
                TrackInstrumentSource::Vst3(_) => InstrumentSourceKind::Vst3,
            },
        }
    }
}

fn inspect_audio_clip(
    clip: &AudioClip,
    timebase: &ProjectTimebase,
    selection: Option<SelectionTicks>,
) -> Result<Option<ClipInspection>, ApplicationError> {
    let end_tick = clip
        .start_tick
        .0
        .saturating_add(timebase.duration_to_ticks(clip.start_tick, clip.timeline_duration));
    if !includes_range(selection, clip.start_tick.0, end_tick) {
        return Ok(None);
    }
    Ok(Some(ClipInspection::Audio {
        id: clip.id.clone(),
        name: clip.name.clone(),
        track_id: clip.track_id.clone(),
        start: timebase.tick_to_musical_position(clip.start_tick)?,
        end: timebase.tick_to_musical_position(TimelineTick(end_tick))?,
        muted: clip.muted,
        loop_enabled: clip.loop_enabled,
        asset_id: clip.asset_id.clone(),
    }))
}

fn inspect_midi_clip(
    clip: &MidiClip,
    timebase: &ProjectTimebase,
    selection: Option<SelectionTicks>,
) -> Result<Option<ClipInspection>, ApplicationError> {
    let end_tick = clip.start_tick.0.saturating_add(clip.duration_ticks);
    if !includes_range(selection, clip.start_tick.0, end_tick) {
        return Ok(None);
    }
    let (note_count, event_count) = midi_counts(clip, selection);
    Ok(Some(ClipInspection::Midi {
        id: clip.id.clone(),
        name: clip.name.clone(),
        track_id: clip.track_id.clone(),
        start: timebase.tick_to_musical_position(clip.start_tick)?,
        end: timebase.tick_to_musical_position(TimelineTick(end_tick))?,
        muted: clip.muted,
        loop_enabled: clip.loop_enabled,
        note_count,
        event_count,
    }))
}

fn midi_counts(clip: &MidiClip, selection: Option<SelectionTicks>) -> (usize, usize) {
    let Some(selection) = selection else {
        return (clip.notes.len(), clip.events.len());
    };
    let notes = clip
        .notes
        .iter()
        .filter(|note| {
            let start = clip.start_tick.0.saturating_add(note.start_tick.0);
            let end = start.saturating_add(note.duration_ticks);
            includes_range(Some(selection), start, end)
        })
        .count();
    let events = clip
        .events
        .iter()
        .filter(|event| {
            includes_point(
                Some(selection),
                clip.start_tick.0.saturating_add(event.tick.0),
            )
        })
        .count();
    (notes, events)
}

fn clip_sort_key(clip: &ClipInspection) -> (MusicalPosition, &ClipId) {
    match clip {
        ClipInspection::Audio { start, id, .. } | ClipInspection::Midi { start, id, .. } => {
            (*start, id)
        }
    }
}

fn compare_positions(left: MusicalPosition, right: MusicalPosition) -> Ordering {
    left.bar
        .cmp(&right.bar)
        .then_with(|| left.beat.cmp(&right.beat))
        .then_with(|| {
            (u64::from(left.offset.numerator) * u64::from(right.offset.denominator))
                .cmp(&(u64::from(right.offset.numerator) * u64::from(left.offset.denominator)))
        })
}

fn includes_range(selection: Option<SelectionTicks>, start: u64, end: u64) -> bool {
    selection.is_none_or(|selection| start < selection.end && end > selection.start)
}

fn includes_point(selection: Option<SelectionTicks>, point: u64) -> bool {
    selection.is_none_or(|selection| selection.start <= point && point < selection.end)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{automation_lane_id, clip_id, device_id, track_id};
    use crate::{
        AutomationLane, CreativeSession, HarmonyChord, HarmonyEvent, MidiClip, MidiEvent,
        MidiEventKind, MidiNote, TimelineRegion, Track, TrackInstrument,
    };

    fn canonical(session: CreativeSession) -> CanonicalState {
        crate::test_support::app_core(session).canonical_state()
    }

    #[test]
    fn empty_session_is_inspectable_without_mutation_data() {
        let canonical = canonical(CreativeSession::new(1));
        let inspection = inspect_canonical_state(
            &canonical,
            SessionInspectionQuery {
                start: None,
                end: None,
                track_id: None,
            },
        )
        .unwrap();

        assert_eq!(inspection.counts.tracks, 0);
        assert_eq!(inspection.project.content_end, None);
        assert_eq!(inspection.history, canonical.history);
        let json = serde_json::to_value(inspection).unwrap();
        assert!(json.get("sequence").is_none());
        assert!(json.to_string().contains("contentEnd"));
    }

    #[test]
    fn range_uses_half_open_object_and_point_semantics() {
        let mut session = CreativeSession::new(1);
        session
            .arrangement
            .tracks
            .push(Track::instrument(track_id("track:keys"), "Keys".into()));
        session.arrangement.midi_clips.push(MidiClip {
            instrument_control_events: Vec::new(),
            id: clip_id("clip:keys"),
            name: "Keys".into(),
            track_id: track_id("track:keys"),
            asset_id: None,
            start_tick: TimelineTick(960),
            duration_ticks: 7_680,
            notes: vec![
                MidiNote {
                    lyric: None,
                    id: "note:inside".into(),
                    note: 60,
                    start_tick: TimelineTick(3_000),
                    duration_ticks: 480,
                    velocity: 100,
                    channel: 1,
                },
                MidiNote {
                    lyric: None,
                    id: "note:outside".into(),
                    note: 62,
                    start_tick: TimelineTick(7_000),
                    duration_ticks: 100,
                    velocity: 100,
                    channel: 1,
                },
            ],
            events: vec![MidiEvent {
                id: "event:boundary".into(),
                kind: MidiEventKind::ControlChange,
                tick: TimelineTick(6_720),
                channel: 1,
                data1: 1,
                data2: 2,
            }],
            muted: false,
            loop_enabled: false,
            recording_take_id: None,
        });

        let inspection = inspect_canonical_state(
            &canonical(session),
            SessionInspectionQuery {
                start: Some("2:1".parse().unwrap()),
                end: Some("3:1".parse().unwrap()),
                track_id: Some(track_id("track:keys")),
            },
        )
        .unwrap();

        assert_eq!(inspection.counts.tracks, 1);
        assert_eq!(inspection.counts.midi_clips, 1);
        assert_eq!(inspection.counts.midi_notes, 1);
        assert_eq!(inspection.counts.midi_events, 0);
    }

    #[test]
    fn range_filters_arrangement_objects_and_automation_points_at_boundaries() {
        let mut session = CreativeSession::new(1);
        session
            .arrangement
            .tracks
            .push(Track::instrument(track_id("track:keys"), "Keys".into()));
        let chord = HarmonyChord::resolve("C").unwrap();
        session.arrangement.regions = vec![
            TimelineRegion {
                id: "region:before".into(),
                name: "Before".into(),
                start_tick: TimelineTick(0),
                end_tick: TimelineTick(960),
            },
            TimelineRegion {
                id: "region:inside".into(),
                name: "Inside".into(),
                start_tick: TimelineTick(960),
                end_tick: TimelineTick(1_920),
            },
            TimelineRegion {
                id: "region:after".into(),
                name: "After".into(),
                start_tick: TimelineTick(1_920),
                end_tick: TimelineTick(2_880),
            },
        ];
        session.arrangement.harmony_events = vec![
            HarmonyEvent {
                id: "harmony:before".into(),
                start_tick: TimelineTick(0),
                end_tick: TimelineTick(960),
                chord: chord.clone(),
            },
            HarmonyEvent {
                id: "harmony:inside".into(),
                start_tick: TimelineTick(960),
                end_tick: TimelineTick(1_920),
                chord,
            },
            HarmonyEvent {
                id: "harmony:after".into(),
                start_tick: TimelineTick(1_920),
                end_tick: TimelineTick(2_880),
                chord: HarmonyChord::resolve("G").unwrap(),
            },
        ];
        let markers = vec![
            crate::Marker {
                id: "marker:start".into(),
                name: "Start".into(),
                tick: 960,
            },
            crate::Marker {
                id: "marker:end".into(),
                name: "End".into(),
                tick: 1_920,
            },
        ];
        session.arrangement.automation_lanes = vec![AutomationLane {
            id: automation_lane_id("lane:volume"),
            target: crate::AutomationTarget::TrackMix {
                track_id: track_id("track:keys"),
                parameter: crate::TrackMixParameter::Volume,
            },
            interpolation: crate::AutomationInterpolation::Linear,
            points: vec![
                crate::AutomationPoint {
                    id: "point:start".into(),
                    tick: TimelineTick(960),
                    value: 0.5,
                },
                crate::AutomationPoint {
                    id: "point:end".into(),
                    tick: TimelineTick(1_920),
                    value: 0.75,
                },
            ],
        }];

        let mut state = canonical(session.clone());
        state.work.markers = markers;
        let inspection = inspect_canonical_state(
            &state,
            SessionInspectionQuery {
                start: Some("1:2".parse().unwrap()),
                end: Some("1:3".parse().unwrap()),
                track_id: Some(track_id("track:keys")),
            },
        )
        .unwrap();

        assert_eq!(
            inspection
                .regions
                .iter()
                .map(|region| region.id.as_str())
                .collect::<Vec<_>>(),
            vec!["region:inside"]
        );
        assert_eq!(
            inspection
                .harmony_events
                .iter()
                .map(|event| event.id.as_str())
                .collect::<Vec<_>>(),
            vec!["harmony:inside"]
        );
        assert_eq!(
            inspection
                .markers
                .iter()
                .map(|marker| marker.id.as_str())
                .collect::<Vec<_>>(),
            vec!["marker:start"]
        );
        assert_eq!(inspection.counts.automation_points, 1);

        let outside = inspect_canonical_state(
            &canonical(session),
            SessionInspectionQuery {
                start: Some("2:1".parse().unwrap()),
                end: Some("2:2".parse().unwrap()),
                track_id: Some(track_id("track:keys")),
            },
        )
        .unwrap();
        assert_eq!(outside.counts.automation_lanes, 1);
        assert_eq!(outside.counts.automation_points, 0);
    }

    #[test]
    fn inspection_has_no_fixed_structural_cap_and_omits_detail_payloads() {
        let mut session = CreativeSession::new(1);
        let mut track = Track::instrument(track_id("track:keys"), "Keys".into());
        track.instrument = Some(
            TrackInstrument::vst3(
                device_id("device:synth"),
                "Synth".into(),
                "synth.vst3".into(),
            )
            .unwrap(),
        );
        session.arrangement.tracks.push(track);
        session.arrangement.midi_clips = (0..129)
            .map(|index| MidiClip {
                instrument_control_events: Vec::new(),
                id: clip_id(&format!("clip:{index}")),
                name: format!("Clip {index}"),
                track_id: track_id("track:keys"),
                asset_id: None,
                start_tick: TimelineTick(index * 960),
                duration_ticks: 960,
                notes: vec![MidiNote {
                    lyric: None,
                    id: format!("note:{index}"),
                    note: 60,
                    start_tick: TimelineTick(0),
                    duration_ticks: 480,
                    velocity: 100,
                    channel: 1,
                }],
                events: vec![MidiEvent {
                    id: format!("event:{index}"),
                    kind: MidiEventKind::ControlChange,
                    tick: TimelineTick(0),
                    channel: 1,
                    data1: 1,
                    data2: 2,
                }],
                muted: false,
                loop_enabled: false,
                recording_take_id: None,
            })
            .collect();
        session.arrangement.harmony_events = (0..129)
            .map(|index| HarmonyEvent {
                id: format!("harmony:{index}"),
                start_tick: TimelineTick(index * 960),
                end_tick: TimelineTick((index + 1) * 960),
                chord: HarmonyChord::resolve("C").unwrap(),
            })
            .collect();
        session.arrangement.automation_lanes = vec![AutomationLane {
            id: automation_lane_id("lane:volume"),
            target: crate::AutomationTarget::TrackMix {
                track_id: track_id("track:keys"),
                parameter: crate::TrackMixParameter::Volume,
            },
            interpolation: crate::AutomationInterpolation::Linear,
            points: vec![crate::AutomationPoint {
                id: "point:volume".into(),
                tick: TimelineTick(0),
                value: 0.5,
            }],
        }];

        let inspection = inspect_canonical_state(
            &canonical(session),
            SessionInspectionQuery {
                start: None,
                end: None,
                track_id: None,
            },
        )
        .unwrap();

        assert_eq!(inspection.counts.midi_clips, 129);
        assert_eq!(inspection.counts.midi_notes, 129);
        assert_eq!(inspection.counts.midi_events, 129);
        assert_eq!(inspection.counts.harmony_events, 129);
        assert_eq!(inspection.counts.automation_lanes, 1);
        assert_eq!(inspection.counts.automation_points, 1);
        assert_eq!(
            inspection.tracks[0].instrument.as_ref().unwrap().id,
            device_id("device:synth")
        );
        let encoded = serde_json::to_string(&inspection).unwrap();
        for field in ["notes", "events", "points", "stateData", "parameterValues"] {
            assert!(!encoded.contains(field), "unexpected field {field}");
        }
    }

    #[test]
    fn harmony_inspection_preserves_gaps_without_synthesizing_no_chord_events() {
        let mut session = CreativeSession::new(1);
        session.arrangement.harmony_events = vec![
            HarmonyEvent {
                id: "harmony:c".into(),
                start_tick: TimelineTick(0),
                end_tick: TimelineTick(960),
                chord: HarmonyChord::resolve("C").unwrap(),
            },
            HarmonyEvent {
                id: "harmony:g".into(),
                start_tick: TimelineTick(1_920),
                end_tick: TimelineTick(2_880),
                chord: HarmonyChord::resolve("G").unwrap(),
            },
        ];

        let inspection = inspect_canonical_state(
            &canonical(session),
            SessionInspectionQuery {
                start: None,
                end: None,
                track_id: None,
            },
        )
        .unwrap();

        assert_eq!(inspection.harmony_events.len(), 2);
        assert!(
            inspection
                .harmony_events
                .iter()
                .all(|event| event.chord.name != "N.C.")
        );
    }

    #[test]
    fn incomplete_ranges_and_unknown_tracks_are_rejected() {
        let session = canonical(CreativeSession::new(1));
        let error = inspect_canonical_state(
            &session,
            SessionInspectionQuery {
                start: Some("1:1".parse().unwrap()),
                end: None,
                track_id: None,
            },
        )
        .unwrap_err();
        assert_eq!(
            error,
            ApplicationError::InvalidCommand("inspection range requires both start and end".into())
        );

        let error = inspect_canonical_state(
            &session,
            SessionInspectionQuery {
                start: Some("2:1".parse().unwrap()),
                end: Some("2:1".parse().unwrap()),
                track_id: None,
            },
        )
        .unwrap_err();
        assert_eq!(
            error,
            ApplicationError::InvalidCommand("inspection range end must be after start".into())
        );

        let error = inspect_canonical_state(
            &session,
            SessionInspectionQuery {
                start: None,
                end: None,
                track_id: Some(track_id("track:missing")),
            },
        )
        .unwrap_err();
        assert_eq!(
            error,
            ApplicationError::InvalidCommand("track is not registered: track:missing".into())
        );
    }
}
