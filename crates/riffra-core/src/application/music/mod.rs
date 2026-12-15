//! Music-oriented application operations over the canonical arrangement.

mod harmony;
mod phrase;

pub use harmony::{
    ChordVoicingInput, HarmonyEventInput, HarmonyEventPatch, HarmonyRealizeSelection,
    MusicalHarmonyEventView, list_harmony_events, resolve_harmony_chord,
};
pub use phrase::{ResolvedPhrase, ResolvedPhraseNote, resolve_phrase_pattern};

use super::*;
use crate::domain::music::{gcd_u128, rational_to_ticks};
use crate::domain::{
    MidiNote, MusicalDuration, MusicalOffset, MusicalPitch, MusicalPosition, MusicalTimeDelta,
    ProjectTimebase, TimelineRegion, TimelineTick,
};
use crate::{DomainError, InputLocation};
use serde::{Deserialize, Serialize};

/// A MIDI note described using musical position, duration, and pitch values.
#[derive(Clone, Debug, Deserialize, Serialize, ts_rs::TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct MusicalMidiNoteInput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub lyric: Option<String>,
    pub pitch: MusicalPitch,
    pub position: MusicalPosition,
    pub duration: MusicalDuration,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "optional_non_null"
    )]
    #[ts(optional, type = "number")]
    #[schemars(with = "u8")]
    pub velocity: Option<u8>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "optional_non_null"
    )]
    #[ts(optional, type = "number")]
    #[schemars(with = "u8")]
    pub channel: Option<u8>,
}

/// A MIDI note exposed in musical coordinates rather than timeline ticks.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
pub struct MusicalMidiNoteView {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub lyric: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub pitch: MusicalPitch,
    pub position: MusicalPosition,
    pub duration: MusicalDuration,
    pub velocity: u8,
    pub channel: u8,
}

/// Scope for a music-level Note query or transform.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MusicalNoteScope {
    /// One Clip to inspect, when supplied.
    pub clip_id: Option<ClipId>,
    /// One Track whose MIDI Clips should be inspected, when supplied.
    pub track_id: Option<TrackId>,
}

/// Parameters for the lightweight Note query.
#[derive(Clone, Debug)]
pub struct MusicalNoteListRequest {
    /// Clip or Track scope.
    pub scope: MusicalNoteScope,
    /// Optional half-open musical range.
    pub start: Option<MusicalPosition>,
    /// Optional half-open musical range end.
    pub end: Option<MusicalPosition>,
    /// Whether stable Note IDs should be included.
    pub include_ids: bool,
    /// Whether to return raw Clip-relative MIDI values instead of musical values.
    pub raw: bool,
}

/// A grouped Note query response.
#[derive(Clone, Debug, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
pub struct MusicalNoteListView {
    /// Number of Notes across all returned Clips.
    pub count: usize,
    /// Raw timebase metadata, included only for raw responses.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timebase: Option<MusicalNoteTimebaseView>,
    /// Notes grouped by Clip.
    pub clips: Vec<MusicalNoteClipView>,
}

/// The project timebase needed to interpret raw Note ticks.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
pub struct MusicalNoteTimebaseView {
    pub ppq: u32,
    pub time_signature_numerator: u8,
    pub time_signature_denominator: u8,
}

/// A Clip group in a Note query response.
#[derive(Clone, Debug, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
pub struct MusicalNoteClipView {
    pub clip_id: ClipId,
    /// Timeline Clip start, present only for raw responses.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start_tick: Option<u64>,
    pub notes: Vec<MusicalNoteListNoteView>,
}

/// One Note in either the musical or raw response representation.
#[derive(Clone, Debug, Serialize, Deserialize, ts_rs::TS)]
#[serde(untagged)]
pub enum MusicalNoteListNoteView {
    /// A Note represented by musical coordinates.
    Musical(MusicalMidiNoteView),
    /// A Note represented by Clip-relative MIDI values.
    Raw(RawMidiNoteView),
}

/// A raw MIDI Note with Clip-relative timing.
#[derive(Clone, Debug, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
pub struct RawMidiNoteView {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub lyric: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub pitch: u8,
    /// Arrangement-absolute timeline position.
    pub absolute_tick: u64,
    /// Position relative to the containing MIDI Clip.
    pub start_tick: u64,
    pub duration_ticks: u64,
    pub velocity: u8,
    pub channel: u8,
}

/// Parameters for an atomic music-level Note transform.
#[derive(Clone, Debug)]
pub struct MusicalNoteTransformRequest {
    /// Clip or Track scope.
    pub scope: MusicalNoteScope,
    /// Half-open range used to select Note start positions.
    pub start: Option<MusicalPosition>,
    /// Half-open range end used to select Note start positions.
    pub end: Option<MusicalPosition>,
    /// Optional pre-transform pitch filter.
    pub pitch: Option<MusicalPitch>,
    /// Optional pre-transform MIDI channel filter.
    pub channel: Option<u8>,
    /// Signed musical displacement.
    pub timing_offset: Option<MusicalTimeDelta>,
    /// Velocity displacement, clamped to the MIDI range.
    pub velocity_offset: Option<i32>,
    /// Pitch displacement in semitones.
    pub transpose_semitones: Option<i16>,
}

/// An optional field that may be omitted but never set to `null`.
mod optional_non_null {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub(super) fn serialize<S, T>(value: &Option<T>, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
        T: Serialize,
    {
        value.serialize(serializer)
    }

    pub(super) fn deserialize<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
    where
        D: Deserializer<'de>,
        T: Deserialize<'de>,
    {
        let value = serde_json::Value::deserialize(deserializer)?;
        if value.is_null() {
            return Err(serde::de::Error::custom("expected a value, found null"));
        }
        T::deserialize(value)
            .map(Some)
            .map_err(serde::de::Error::custom)
    }
}

/// Partial update for a MIDI note expressed in musical coordinates.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MusicalMidiNotePatch {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "super::deserialize_present_option"
    )]
    pub lyric: Option<Option<String>>,
    pub pitch: Option<MusicalPitch>,
    pub position: Option<MusicalPosition>,
    pub duration: Option<MusicalDuration>,
    pub velocity: Option<u8>,
    pub channel: Option<u8>,
}

/// A music-level view of a named timeline range.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
pub struct MusicalRegionView {
    pub id: String,
    pub name: String,
    pub start: MusicalPosition,
    pub end: MusicalPosition,
}

/// Lists MIDI notes from a canonical session using absolute musical positions.
///
/// # Errors
/// Returns an error when the scope, range, or note positions are invalid.
pub fn list_musical_notes(
    session: &CreativeSession,
    request: MusicalNoteListRequest,
) -> Result<MusicalNoteListView, ApplicationError> {
    let timebase = session.arrangement.timebase.clone();
    if let Some(track_id) = request.scope.track_id.as_ref()
        && !session
            .arrangement
            .tracks
            .iter()
            .any(|track| track.id == *track_id)
    {
        return Err(ApplicationError::InvalidCommand(format!(
            "track '{track_id}' is not registered"
        )));
    }
    let query = resolve_note_range(&timebase, request.start, request.end)?;
    let mut clips = select_note_clips(&session.arrangement.midi_clips, &request.scope)?;
    clips.sort_by(|left, right| {
        left.start_tick
            .cmp(&right.start_tick)
            .then_with(|| left.id.cmp(&right.id))
    });
    if request.scope.track_id.is_some() && query.is_none() {
        return Err(ApplicationError::InvalidCommand(
            "track note list requires both start and end".into(),
        ));
    }
    let clip_views = clips
        .into_iter()
        .filter_map(|clip| {
            let mut notes = clip
                .notes
                .iter()
                .filter(|note| note_overlaps_range(clip, note, query))
                .collect::<Vec<_>>();
            notes.sort_by(|left, right| {
                (left.start_tick, left.note, &left.id).cmp(&(
                    right.start_tick,
                    right.note,
                    &right.id,
                ))
            });
            if request.scope.track_id.is_some() && notes.is_empty() {
                return None;
            }
            let notes = notes
                .into_iter()
                .map(
                    |note| -> Result<MusicalNoteListNoteView, ApplicationError> {
                        if request.raw {
                            Ok(MusicalNoteListNoteView::Raw(RawMidiNoteView {
                                lyric: note.lyric.clone(),
                                id: request.include_ids.then(|| note.id.clone()),
                                pitch: note.note,
                                absolute_tick: clip
                                    .start_tick
                                    .0
                                    .checked_add(note.start_tick.0)
                                    .ok_or_else(|| {
                                        ApplicationError::InvalidCommand(
                                            "absolute note tick overflows u64".into(),
                                        )
                                    })?,
                                start_tick: note.start_tick.0,
                                duration_ticks: note.duration_ticks,
                                velocity: note.velocity,
                                channel: note.channel,
                            }))
                        } else {
                            Ok(MusicalNoteListNoteView::Musical(musical_note_view(
                                &timebase,
                                clip.start_tick,
                                note,
                                request.include_ids,
                            )?))
                        }
                    },
                )
                .collect::<Result<Vec<_>, ApplicationError>>();
            Some(notes.map(|notes| MusicalNoteClipView {
                clip_id: clip.id.clone(),
                start_tick: request.raw.then_some(clip.start_tick.0),
                notes,
            }))
        })
        .collect::<Result<Vec<_>, ApplicationError>>()?;
    let count = clip_views.iter().map(|clip| clip.notes.len()).sum();
    Ok(MusicalNoteListView {
        count,
        timebase: request.raw.then_some(MusicalNoteTimebaseView {
            ppq: timebase.ppq,
            time_signature_numerator: timebase.time_signature_changes[0].numerator,
            time_signature_denominator: timebase.time_signature_changes[0].denominator,
        }),
        clips: clip_views,
    })
}

/// Gets one MIDI note from a canonical session using musical coordinates.
///
/// # Errors
/// Returns an error when the Clip or Note is not registered.
pub fn get_musical_note(
    session: &CreativeSession,
    clip_id: &ClipId,
    note_id: &str,
) -> Result<MusicalMidiNoteView, ApplicationError> {
    let timebase = session.arrangement.timebase.clone();
    let clip = session
        .arrangement
        .midi_clips
        .iter()
        .find(|clip| clip.id == *clip_id)
        .ok_or_else(|| {
            ApplicationError::InvalidCommand(format!("midi clip '{clip_id}' is not registered"))
        })?;
    let note = clip
        .notes
        .iter()
        .find(|note| note.id == note_id)
        .ok_or_else(|| {
            ApplicationError::InvalidCommand(format!("midi note '{note_id}' is not registered"))
        })?;
    musical_note_view(&timebase, clip.start_tick, note, true)
}

/// Lists named timeline ranges from a canonical session.
///
/// # Errors
///
/// Returns an error when a region position cannot be represented by the
/// session timebase.
pub fn list_regions(session: &CreativeSession) -> Result<Vec<MusicalRegionView>, ApplicationError> {
    let timebase = &session.arrangement.timebase;
    session
        .arrangement
        .regions
        .iter()
        .map(|region| {
            Ok(MusicalRegionView {
                id: region.id.clone(),
                name: region.name.clone(),
                start: timebase.tick_to_musical_position(region.start_tick)?,
                end: timebase.tick_to_musical_position(region.end_tick)?,
            })
        })
        .collect()
}

#[derive(Clone)]
struct ResolvedMidiNoteInput {
    lyric: Option<String>,
    pitch: u8,
    absolute_start_tick: TimelineTick,
    duration_ticks: u64,
    velocity: u8,
    channel: u8,
}

impl<'a, S> Application<'a, S>
where
    S: ProjectStorage + ?Sized,
{
    /// Creates a MIDI Clip from absolute musical positions and returns its
    /// Core-allocated identity.
    ///
    /// # Errors
    ///
    /// Returns an error when a musical position is invalid, the range is not
    /// positive, the Track is missing or not an Instrument Track, or the
    /// canonical commit cannot be persisted.
    pub fn create_musical_midi_clip_with_created_ids(
        &mut self,
        track_id: &TrackId,
        start: MusicalPosition,
        end: MusicalPosition,
        name: Option<String>,
    ) -> Result<ApplicationMutation, ApplicationError> {
        let mut created_entity_ids = CreatedEntityIds::new();
        let session = self.commit_arrangement(|arrangement| {
            let start_tick = arrangement.timebase.musical_position_to_tick(start)?;
            let end_tick = arrangement.timebase.musical_position_to_tick(end)?;
            let duration_ticks = end_tick.0.checked_sub(start_tick.0).ok_or_else(|| {
                crate::DomainError::InvalidMusicalValue(
                    "musical clip end must be after its start".into(),
                )
            })?;
            if duration_ticks == 0 {
                return Err(crate::DomainError::InvalidMusicalValue(
                    "musical clip end must be after its start".into(),
                )
                .into());
            }
            let id = super::arrangement::create_midi_clip_in_arrangement(
                arrangement,
                track_id,
                start_tick,
                duration_ticks,
                name,
            )?;
            record_created(
                &mut created_entity_ids,
                CreatedEntityKind::MidiClips,
                id.to_string(),
            );
            Ok(())
        })?;
        Ok(ApplicationMutation::new(session, created_entity_ids))
    }

    /// Inserts MIDI notes at absolute musical positions and returns their
    /// Core-allocated identities.
    ///
    /// # Errors
    ///
    /// Returns an error when the input is empty, a musical value is invalid,
    /// a note precedes the Clip, the Clip is missing, or the canonical commit
    /// cannot be persisted.
    pub fn insert_musical_notes_with_created_ids(
        &mut self,
        clip_id: &ClipId,
        clip_to_end: bool,
        inputs: Vec<MusicalMidiNoteInput>,
    ) -> Result<ApplicationMutation, ApplicationError> {
        if inputs.is_empty() {
            return Err(ApplicationError::InvalidCommand(
                "at least one musical midi note is required".into(),
            ));
        }
        let mut created_entity_ids = CreatedEntityIds::new();
        let session = self.commit_arrangement(|arrangement| {
            let available_notes = available_midi_note_capacity(arrangement, clip_id)?;
            if inputs.len() > available_notes {
                return Err(too_many_midi_notes().into());
            }
            let timebase = arrangement.timebase.clone();
            let notes = inputs
                .into_iter()
                .enumerate()
                .map(|(index, input)| {
                    resolve_musical_note(&timebase, input).map_err(|error| {
                        ApplicationError::InvalidInput {
                            location: InputLocation {
                                collection: "notes".into(),
                                index,
                                field: None,
                            },
                            message: error.to_string(),
                        }
                    })
                })
                .collect::<Result<Vec<_>, _>>()?;
            let ids = insert_resolved_midi_notes_in_arrangement(
                arrangement,
                clip_id,
                clip_to_end,
                notes,
            )?;
            for id in ids {
                record_created(&mut created_entity_ids, CreatedEntityKind::MidiNotes, id);
            }
            Ok(())
        })?;
        Ok(ApplicationMutation::new(session, created_entity_ids))
    }

    /// Lists MIDI notes using absolute musical positions.
    pub fn list_musical_notes(
        &self,
        request: MusicalNoteListRequest,
    ) -> Result<MusicalNoteListView, ApplicationError> {
        let snapshot = self.core.snapshot();
        list_musical_notes(&snapshot.session, request)
    }

    /// Applies one atomic music-level transform to Notes selected by scope and
    /// pre-transform musical conditions.
    pub fn transform_musical_notes(
        &mut self,
        request: MusicalNoteTransformRequest,
    ) -> Result<ApplicationMutation, ApplicationError> {
        if request
            .channel
            .is_some_and(|channel| !(1..=16).contains(&channel))
        {
            return Err(ApplicationError::InvalidCommand(
                "note transform channel must be between 1 and 16".into(),
            ));
        }
        let has_change = request
            .timing_offset
            .is_some_and(|offset| offset.numerator != 0)
            || request.velocity_offset.is_some_and(|offset| offset != 0)
            || request
                .transpose_semitones
                .is_some_and(|semitones| semitones != 0);
        if !has_change {
            return Err(ApplicationError::InvalidCommand(
                "note transform must change at least one value".into(),
            ));
        }
        let mut matched = false;
        let mutation = self.commit_arrangement_with_created_ids(|arrangement, _| {
            let timebase = arrangement.timebase.clone();
            if let Some(track_id) = request.scope.track_id.as_ref()
                && !arrangement.tracks.iter().any(|track| track.id == *track_id)
            {
                return Err(ApplicationError::InvalidCommand(format!(
                    "track '{track_id}' is not registered"
                )));
            }
            let query = resolve_note_range(&timebase, request.start, request.end)?;
            if request.scope.track_id.is_some() && query.is_none() {
                return Err(ApplicationError::InvalidCommand(
                    "track note transform requires both start and end".into(),
                ));
            }
            let timing_ticks = request
                .timing_offset
                .map(|offset| timebase.musical_time_delta_to_ticks(offset))
                .transpose()?;
            let clip_ids = select_note_clips(&arrangement.midi_clips, &request.scope)?
                .into_iter()
                .map(|clip| clip.id.clone())
                .collect::<Vec<_>>();
            for clip_id in clip_ids {
                let track_id = {
                    let clip = arrangement
                        .midi_clips
                        .iter_mut()
                        .find(|clip| clip.id == clip_id)
                        .expect("selected clip remains in arrangement");
                    for note in &mut clip.notes {
                        let absolute_start = clip
                            .start_tick
                            .0
                            .checked_add(note.start_tick.0)
                            .ok_or_else(|| {
                                ApplicationError::InvalidCommand(
                                    "MIDI note position is too large".into(),
                                )
                            })?;
                        if !note_starts_in_range(absolute_start, query)
                            || request
                                .pitch
                                .is_some_and(|pitch| pitch.midi_pitch() != note.note)
                            || request
                                .channel
                                .is_some_and(|channel| channel != note.channel)
                        {
                            continue;
                        }
                        matched = true;
                        let next_start = timing_ticks
                            .map(|offset| i128::from(note.start_tick.0) + i128::from(offset))
                            .unwrap_or_else(|| i128::from(note.start_tick.0));
                        let next_end = next_start + i128::from(note.duration_ticks);
                        if next_start < 0 || next_end > i128::from(clip.duration_ticks) {
                            return Err(ApplicationError::InvalidCommand(
                                "note transform would move a note outside its MIDI clip".into(),
                            ));
                        }
                        if let Some(transpose) = request.transpose_semitones {
                            let next_pitch = i32::from(note.note) + i32::from(transpose);
                            if !(0..=i32::from(crate::MIDI_DATA_MAX)).contains(&next_pitch) {
                                return Err(ApplicationError::InvalidCommand(
                                    "note transform would move a pitch outside the MIDI range"
                                        .into(),
                                ));
                            }
                            note.note = u8::try_from(next_pitch).expect("pitch range was checked");
                        }
                        if let Some(offset) = request.velocity_offset {
                            let next_velocity =
                                i32::from(note.velocity).saturating_add(offset).clamp(
                                    i32::from(crate::MIDI_VELOCITY_MIN),
                                    i32::from(crate::MIDI_DATA_MAX),
                                );
                            note.velocity =
                                u8::try_from(next_velocity).expect("velocity was clamped");
                        }
                        note.start_tick = TimelineTick(
                            u64::try_from(next_start).expect("note start was checked non-negative"),
                        );
                    }
                    clip.track_id.clone()
                };
                let track = arrangement.tracks.iter().find(|track| track.id == track_id);
                let clip = arrangement
                    .midi_clips
                    .iter()
                    .find(|clip| clip.id == clip_id)
                    .expect("selected clip remains in arrangement");
                clip.validate_and_normalize(track)
                    .map_err(DomainError::InvalidClip)?;
            }
            if !matched {
                return Err(ApplicationError::InvalidCommand(
                    "note selection matched no notes".into(),
                ));
            }
            arrangement.revision = arrangement.revision.saturating_add(1);
            Ok(())
        })?;
        Ok(mutation)
    }

    /// Gets one MIDI note using musical coordinates.
    pub fn get_musical_note(
        &self,
        clip_id: &ClipId,
        note_id: &str,
    ) -> Result<MusicalMidiNoteView, ApplicationError> {
        let snapshot = self.core.snapshot();
        get_musical_note(&snapshot.session, clip_id, note_id)
    }

    /// Updates one MIDI note using only the supplied musical fields.
    pub fn update_musical_note(
        &mut self,
        clip_id: &ClipId,
        note_id: &str,
        patch: MusicalMidiNotePatch,
    ) -> Result<Arc<CreativeSession>, ApplicationError> {
        if patch.pitch.is_none()
            && patch.position.is_none()
            && patch.duration.is_none()
            && patch.velocity.is_none()
            && patch.channel.is_none()
            && patch.lyric.is_none()
        {
            return Err(ApplicationError::InvalidCommand(
                "at least one musical note field is required".into(),
            ));
        }
        let session = self.get_session()?;
        let timebase = session.arrangement.timebase.clone();
        let clip_start = session
            .arrangement
            .midi_clips
            .iter()
            .find(|clip| clip.id == *clip_id)
            .ok_or_else(|| {
                ApplicationError::InvalidCommand(format!("midi clip '{clip_id}' is not registered"))
            })?
            .start_tick;
        let raw_patch = MidiNotePatch {
            lyric: patch.lyric,
            note: patch.pitch.map(MusicalPitch::midi_pitch),
            start_tick: patch
                .position
                .map(|position| timebase.musical_position_to_tick(position))
                .transpose()?
                .map(|absolute| {
                    absolute.0.checked_sub(clip_start.0).ok_or_else(|| {
                        crate::DomainError::InvalidMusicalValue(
                            "note position must not precede the MIDI clip".into(),
                        )
                    })
                })
                .transpose()?
                .map(TimelineTick),
            duration_ticks: patch
                .duration
                .map(|duration| timebase.musical_duration_to_ticks(duration))
                .transpose()?,
            velocity: patch.velocity,
            channel: patch.channel,
        };
        self.update_midi_notes(
            clip_id,
            vec![MidiNoteUpdate {
                note_id: note_id.to_owned(),
                patch: raw_patch,
            }],
        )
    }

    /// Removes one MIDI note by its stable identity.
    pub fn remove_musical_note(
        &mut self,
        clip_id: &ClipId,
        note_id: &str,
    ) -> Result<Arc<CreativeSession>, ApplicationError> {
        self.remove_midi_note(clip_id, note_id)
    }

    /// Resizes a MIDI Clip using absolute musical positions.
    pub fn resize_musical_midi_clip(
        &mut self,
        clip_id: &ClipId,
        start: Option<MusicalPosition>,
        end: Option<MusicalPosition>,
    ) -> Result<Arc<CreativeSession>, ApplicationError> {
        if start.is_none() && end.is_none() {
            return Err(ApplicationError::InvalidCommand(
                "MIDI clip resize requires a start or end".into(),
            ));
        }
        self.commit_arrangement(|arrangement| {
            let timebase = arrangement.timebase.clone();
            arrangement
                .resize_midi_clip(
                    clip_id,
                    start
                        .map(|value| timebase.musical_position_to_tick(value))
                        .transpose()?,
                    end.map(|value| timebase.musical_position_to_tick(value))
                        .transpose()?,
                )
                .map_err(Into::into)
        })
    }

    /// Lists all named timeline ranges.
    ///
    /// # Errors
    ///
    /// Returns an error when the canonical session cannot be read.
    pub fn list_regions(&self) -> Result<Vec<MusicalRegionView>, ApplicationError> {
        let snapshot = self.core.snapshot();
        list_regions(&snapshot.session)
    }

    /// Adds a named timeline range from absolute musical positions and returns
    /// its Core-allocated identity.
    ///
    /// # Errors
    ///
    /// Returns an error when the name, positions, or range is invalid, or the
    /// canonical commit cannot be persisted.
    pub fn add_region_with_created_ids(
        &mut self,
        name: String,
        start: MusicalPosition,
        end: MusicalPosition,
    ) -> Result<ApplicationMutation, ApplicationError> {
        let name = normalize_region_name(name)?;
        let id = next_id("region");
        let session = self.commit_arrangement(|arrangement| {
            let start_tick = arrangement.timebase.musical_position_to_tick(start)?;
            let end_tick = arrangement.timebase.musical_position_to_tick(end)?;
            arrangement
                .add_region(TimelineRegion {
                    id: id.clone(),
                    name,
                    start_tick,
                    end_tick,
                })
                .map_err(Into::into)
        })?;
        Ok(ApplicationMutation::one(
            session,
            CreatedEntityKind::Regions,
            id,
        ))
    }

    /// Updates a named timeline range using only the supplied fields.
    ///
    /// # Errors
    ///
    /// Returns an error when the region is missing, an updated field is
    /// invalid, or the canonical commit cannot be persisted.
    pub fn update_region(
        &mut self,
        region_id: &str,
        name: Option<String>,
        start: Option<MusicalPosition>,
        end: Option<MusicalPosition>,
    ) -> Result<Arc<CreativeSession>, ApplicationError> {
        let name = name.map(normalize_region_name).transpose()?;
        self.commit_arrangement(|arrangement| {
            let timebase = arrangement.timebase.clone();
            arrangement
                .update_region(
                    region_id,
                    name,
                    start
                        .map(|position| timebase.musical_position_to_tick(position))
                        .transpose()?,
                    end.map(|position| timebase.musical_position_to_tick(position))
                        .transpose()?,
                )
                .map_err(Into::into)
        })
    }

    /// Removes a named timeline range.
    ///
    /// # Errors
    ///
    /// Returns an error when the region is missing or the canonical commit
    /// cannot be persisted.
    pub fn remove_region(
        &mut self,
        region_id: &str,
    ) -> Result<Arc<CreativeSession>, ApplicationError> {
        self.commit_arrangement(|arrangement| {
            arrangement.remove_region(region_id).map_err(Into::into)
        })
    }
}

fn resolve_musical_note(
    timebase: &crate::domain::ProjectTimebase,
    input: MusicalMidiNoteInput,
) -> Result<ResolvedMidiNoteInput, DomainError> {
    let velocity = input.velocity.unwrap_or(100);
    let channel = input.channel.unwrap_or(1);
    if !(crate::MIDI_VELOCITY_MIN..=crate::MIDI_DATA_MAX).contains(&velocity) {
        return Err(DomainError::InvalidMusicalValue(
            "midi velocity must be between 1 and 127".into(),
        ));
    }
    if !(1..=16).contains(&channel) {
        return Err(DomainError::InvalidMusicalValue(
            "midi channel must be between 1 and 16".into(),
        ));
    }
    Ok(ResolvedMidiNoteInput {
        lyric: input.lyric,
        pitch: input.pitch.midi_pitch(),
        absolute_start_tick: timebase.musical_position_to_tick(input.position)?,
        duration_ticks: timebase.musical_duration_to_ticks(input.duration)?,
        velocity,
        channel,
    })
}

fn musical_note_view(
    timebase: &ProjectTimebase,
    clip_start: TimelineTick,
    note: &MidiNote,
    include_id: bool,
) -> Result<MusicalMidiNoteView, ApplicationError> {
    let absolute_start = clip_start.0.checked_add(note.start_tick.0).ok_or_else(|| {
        ApplicationError::InvalidCommand("MIDI note position is too large".into())
    })?;
    Ok(MusicalMidiNoteView {
        lyric: note.lyric.clone(),
        id: include_id.then(|| note.id.clone()),
        pitch: MusicalPitch::from_midi_pitch(note.note)?,
        position: timebase.tick_to_musical_position(TimelineTick(absolute_start))?,
        duration: timebase.ticks_to_musical_duration(note.duration_ticks)?,
        velocity: note.velocity,
        channel: note.channel,
    })
}

fn resolve_note_range(
    timebase: &ProjectTimebase,
    start: Option<MusicalPosition>,
    end: Option<MusicalPosition>,
) -> Result<Option<(TimelineTick, TimelineTick)>, ApplicationError> {
    if start.is_some() != end.is_some() {
        return Err(ApplicationError::InvalidCommand(
            "note range requires both start and end".into(),
        ));
    }
    let range = start
        .zip(end)
        .map(|(start, end)| {
            let start = timebase.musical_position_to_tick(start)?;
            let end = timebase.musical_position_to_tick(end)?;
            if end <= start {
                return Err(ApplicationError::InvalidCommand(
                    "note range must have a positive duration".into(),
                ));
            }
            Ok((start, end))
        })
        .transpose()?;
    Ok(range)
}

fn select_note_clips<'a>(
    clips: &'a [crate::domain::MidiClip],
    scope: &MusicalNoteScope,
) -> Result<Vec<&'a crate::domain::MidiClip>, ApplicationError> {
    match (&scope.clip_id, &scope.track_id) {
        (Some(_), Some(_)) | (None, None) => Err(ApplicationError::InvalidCommand(
            "note scope requires exactly one clipId or trackId".into(),
        )),
        (Some(clip_id), None) => clips
            .iter()
            .find(|clip| clip.id == *clip_id)
            .map(|clip| vec![clip])
            .ok_or_else(|| {
                ApplicationError::InvalidCommand(format!("midi clip '{clip_id}' is not registered"))
            }),
        (None, Some(track_id)) => Ok(clips
            .iter()
            .filter(|clip| clip.track_id == *track_id)
            .collect()),
    }
}

fn note_overlaps_range(
    clip: &crate::domain::MidiClip,
    note: &MidiNote,
    range: Option<(TimelineTick, TimelineTick)>,
) -> bool {
    let Some((start, end)) = range else {
        return true;
    };
    let Some(note_start) = clip.start_tick.0.checked_add(note.start_tick.0) else {
        return false;
    };
    let Some(note_end) = note_start.checked_add(note.duration_ticks) else {
        return false;
    };
    note_start < end.0 && note_end > start.0
}

fn note_starts_in_range(note_start: u64, range: Option<(TimelineTick, TimelineTick)>) -> bool {
    range.is_none_or(|(start, end)| start.0 <= note_start && note_start < end.0)
}

fn insert_resolved_midi_notes_in_arrangement(
    arrangement: &mut crate::domain::Arrangement,
    clip_id: &ClipId,
    clip_to_end: bool,
    inputs: Vec<ResolvedMidiNoteInput>,
) -> Result<Vec<String>, DomainError> {
    if inputs.is_empty() {
        return Err(DomainError::InvalidMusicalValue(
            "at least one musical midi note is required".into(),
        ));
    }
    let (clip_start, clip_duration, clip_name, available_notes) = arrangement
        .midi_clips
        .iter()
        .find(|clip| clip.id == *clip_id)
        .map(|clip| {
            (
                clip.start_tick,
                clip.duration_ticks,
                clip.name.clone(),
                crate::domain::arrangement::MAX_MIDI_NOTES_PER_CLIP.checked_sub(clip.notes.len()),
            )
        })
        .ok_or_else(|| {
            DomainError::InvalidClip(format!("midi clip '{clip_id}' is not registered"))
        })?;
    let available_notes = available_notes.ok_or_else(too_many_midi_notes)?;
    if inputs.len() > available_notes {
        return Err(too_many_midi_notes());
    }
    clip_start.0.checked_add(clip_duration).ok_or_else(|| {
        DomainError::InvalidClip(format!(
            "midi clip '{clip_name}' ({clip_id}) end tick overflows"
        ))
    })?;
    let notes = inputs
        .into_iter()
        .enumerate()
        .map(|(index, input)| {
            let invalid = |reason: &str| DomainError::InvalidMusicalValue(format!("midi clip '{clip_name}' ({clip_id}) input note {index} (pitch {}, absolute start tick {}, duration {}): {reason}", input.pitch, input.absolute_start_tick.0, input.duration_ticks));
            if input.duration_ticks == 0 {
                return Err(invalid("duration is zero"));
            }
            input.absolute_start_tick.0.checked_add(input.duration_ticks).ok_or_else(|| invalid("end tick overflows"))?;
            let start_tick = input
                .absolute_start_tick
                .0
                .checked_sub(clip_start.0)
                .ok_or_else(|| invalid("start precedes the clip"))?;
            if start_tick >= clip_duration {
                return Err(invalid("start is outside the clip"));
            }
            let end = start_tick.checked_add(input.duration_ticks).ok_or_else(|| invalid("end tick overflows"))?;
            let duration_ticks = if end > clip_duration {
                if !clip_to_end { return Err(invalid("end exceeds the clip")); }
                clip_duration - start_tick
            } else { input.duration_ticks };
            Ok(MidiNote {
                lyric: input.lyric,
                id: next_id("note"),
                note: input.pitch,
                start_tick: TimelineTick(start_tick),
                duration_ticks,
                velocity: input.velocity,
                channel: input.channel,
            })
        })
        .collect::<Result<Vec<_>, DomainError>>()?;
    let ids = notes.iter().map(|note| note.id.clone()).collect::<Vec<_>>();
    arrangement.insert_midi_notes(clip_id, notes)?;
    Ok(ids)
}

fn available_midi_note_capacity(
    arrangement: &crate::domain::Arrangement,
    clip_id: &ClipId,
) -> Result<usize, DomainError> {
    arrangement
        .midi_clips
        .iter()
        .find(|clip| clip.id == *clip_id)
        .map(|clip| {
            crate::domain::arrangement::MAX_MIDI_NOTES_PER_CLIP
                .checked_sub(clip.notes.len())
                .ok_or_else(too_many_midi_notes)
        })
        .ok_or_else(|| {
            DomainError::InvalidClip(format!("midi clip '{clip_id}' is not registered"))
        })?
}

fn push_resolved_midi_note(
    notes: &mut Vec<ResolvedMidiNoteInput>,
    available_notes: usize,
    note: ResolvedMidiNoteInput,
) -> Result<(), DomainError> {
    if notes.len() >= available_notes {
        return Err(too_many_midi_notes());
    }
    notes.push(note);
    Ok(())
}

fn too_many_midi_notes() -> DomainError {
    DomainError::InvalidClip(format!(
        "a MIDI clip cannot contain more than {} notes",
        crate::domain::arrangement::MAX_MIDI_NOTES_PER_CLIP
    ))
}

fn repeated_offset_to_ticks(
    timebase: &ProjectTimebase,
    pattern_length: MusicalDuration,
    repeat: u64,
    step_offset: MusicalOffset,
) -> Result<u64, DomainError> {
    let length_numerator = u128::from(pattern_length.numerator)
        .checked_mul(u128::from(repeat))
        .ok_or_else(|| DomainError::InvalidMusicalValue("pattern offset is too large".into()))?;
    let length_denominator = u128::from(pattern_length.denominator);
    let offset_numerator = u128::from(step_offset.numerator);
    let offset_denominator = u128::from(step_offset.denominator);
    let denominator_gcd = gcd_u128(length_denominator, offset_denominator);
    let left_multiplier = offset_denominator / denominator_gcd;
    let right_multiplier = length_denominator / denominator_gcd;
    let numerator = length_numerator
        .checked_mul(left_multiplier)
        .and_then(|value| {
            offset_numerator
                .checked_mul(right_multiplier)
                .and_then(|offset| value.checked_add(offset))
        })
        .ok_or_else(|| DomainError::InvalidMusicalValue("pattern offset is too large".into()))?;
    let denominator = length_denominator
        .checked_mul(left_multiplier)
        .ok_or_else(|| DomainError::InvalidMusicalValue("pattern offset is too large".into()))?;
    rational_to_ticks(timebase, numerator, denominator)
}

fn normalize_region_name(name: String) -> Result<String, ApplicationError> {
    let name = name.trim().chars().take(80).collect::<String>();
    if name.is_empty() {
        return Err(ApplicationError::InvalidCommand(
            "region name must not be empty".into(),
        ));
    }
    Ok(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{MemoryStorage, app_core, commit_source};

    #[test]
    fn musical_note_insert_clips_only_ends_and_is_atomic() {
        let storage = MemoryStorage::default();
        let mut session = CreativeSession::new(1);
        session.arrangement.timebase.ppq = 480;
        session.arrangement.timebase.time_signature_changes[0].numerator = 3;
        session
            .arrangement
            .timebase
            .tempo_changes
            .push(crate::domain::TempoChange {
                tick: 1440,
                bpm: 90.0,
            });
        let mut core = app_core(session);
        let track = core
            .application(&storage, commit_source())
            .add_track_with_created_ids("Vocal", TrackKind::Instrument)
            .unwrap();
        let clip = core
            .application(&storage, commit_source())
            .create_musical_midi_clip_with_created_ids(
                &track.session.arrangement.tracks[0].id,
                "2:1".parse().unwrap(),
                "3:1".parse().unwrap(),
                Some("Vocal".into()),
            )
            .unwrap();
        let clip_id = clip.session.arrangement.midi_clips[0].id.clone();
        let note = |position: &str| MusicalMidiNoteInput {
            lyric: Some("a".into()),
            pitch: "C4".parse().unwrap(),
            position: position.parse().unwrap(),
            duration: "1/4".parse().unwrap(),
            velocity: None,
            channel: None,
        };
        let inputs = vec![note("2:3+1/2"), note("2:3+3/4")];
        let error = core
            .application(&storage, commit_source())
            .insert_musical_notes_with_created_ids(&clip_id, false, inputs.clone())
            .unwrap_err();
        assert!(error.to_string().contains("input note 0"));
        assert!(error.to_string().contains("end exceeds the clip"));
        assert!(
            core.snapshot().session.arrangement.midi_clips[0]
                .notes
                .is_empty()
        );
        let error = core
            .application(&storage, commit_source())
            .insert_musical_notes_with_created_ids(&clip_id, true, vec![note("2:3"), note("3:1")])
            .unwrap_err();
        assert!(error.to_string().contains("input note 1"));
        assert!(
            core.snapshot().session.arrangement.midi_clips[0]
                .notes
                .is_empty()
        );
        let result = core
            .application(&storage, commit_source())
            .insert_musical_notes_with_created_ids(&clip_id, true, inputs)
            .unwrap();
        let notes = &result.session.arrangement.midi_clips[0].notes;
        assert_eq!(
            (notes[0].start_tick.0, notes[0].duration_ticks),
            (1200, 240)
        );
        assert_eq!(
            (notes[1].start_tick.0, notes[1].duration_ticks),
            (1320, 120)
        );
        assert_eq!(storage.revision_writes(), 3);
    }

    #[test]
    fn musical_notes_use_absolute_positions_and_one_commit() {
        let storage = MemoryStorage::default();
        let mut core = app_core(CreativeSession::new(1));
        let track = core
            .application(&storage, commit_source())
            .add_track_with_created_ids("Keys", TrackKind::Instrument)
            .unwrap();
        let track_id = track.session.arrangement.tracks[0].id.clone();
        let clip = core
            .application(&storage, commit_source())
            .create_musical_midi_clip_with_created_ids(
                &track_id,
                "5:1".parse().unwrap(),
                "13:1".parse().unwrap(),
                Some("Piano".into()),
            )
            .unwrap();
        let clip_id = clip.session.arrangement.midi_clips[0].id.clone();
        let inserted = core
            .application(&storage, commit_source())
            .insert_musical_notes_with_created_ids(
                &clip_id,
                false,
                vec![
                    MusicalMidiNoteInput {
                        lyric: None,
                        pitch: "C4".parse().unwrap(),
                        position: "5:1".parse().unwrap(),
                        duration: "1/8".parse().unwrap(),
                        velocity: None,
                        channel: None,
                    },
                    MusicalMidiNoteInput {
                        lyric: None,
                        pitch: "Bb4".parse().unwrap(),
                        position: "6:3+1/3".parse().unwrap(),
                        duration: "1/12".parse().unwrap(),
                        velocity: Some(92),
                        channel: Some(2),
                    },
                    MusicalMidiNoteInput {
                        lyric: None,
                        pitch: "A4".parse().unwrap(),
                        position: "12:4".parse().unwrap(),
                        duration: "1/8".parse().unwrap(),
                        velocity: None,
                        channel: None,
                    },
                ],
            )
            .unwrap();

        let notes = &inserted.session.arrangement.midi_clips[0].notes;
        assert_eq!(notes[0].start_tick, TimelineTick(0));
        assert_eq!(notes[0].duration_ticks, 480);
        assert_eq!(notes[0].note, 60);
        assert_eq!(notes[1].start_tick, TimelineTick(6_080));
        assert_eq!(notes[1].duration_ticks, 320);
        assert_eq!(notes[1].note, 70);
        assert_eq!(notes[2].start_tick, TimelineTick(29_760));
        assert_eq!(notes[2].duration_ticks, 480);
        assert_eq!(notes[2].note, 69);
        assert_eq!(
            inserted.session.arrangement.midi_clips[0].duration_ticks,
            30_720
        );
        assert!(
            core.application(&storage, commit_source())
                .insert_musical_notes_with_created_ids(
                    &clip_id,
                    false,
                    vec![MusicalMidiNoteInput {
                        lyric: None,
                        pitch: "C4".parse().unwrap(),
                        position: "4:4".parse().unwrap(),
                        duration: "1/8".parse().unwrap(),
                        velocity: None,
                        channel: None,
                    }],
                )
                .is_err()
        );
        assert_eq!(storage.revision_writes(), 3);

        let ids = notes.iter().map(|note| note.id.clone()).collect::<Vec<_>>();
        let edits = ids[..2]
            .iter()
            .zip(["き", "み"])
            .map(|(id, lyric)| MidiNoteUpdate {
                note_id: id.clone(),
                patch: MidiNotePatch {
                    lyric: Some(Some(lyric.into())),
                    ..Default::default()
                },
            })
            .collect();
        let session = core
            .application(&storage, commit_source())
            .update_midi_notes(&clip_id, edits)
            .unwrap();
        assert_eq!(
            session.arrangement.midi_clips[0].notes[0].lyric.as_deref(),
            Some("き")
        );
        assert_eq!(
            session.arrangement.midi_clips[0].notes[1].lyric.as_deref(),
            Some("み")
        );
        assert_eq!(storage.revision_writes(), 4);
    }

    #[test]
    fn musical_note_crud_and_clip_resize_keep_absolute_positions() {
        let storage = MemoryStorage::default();
        let mut core = app_core(CreativeSession::new(1));
        let track = core
            .application(&storage, commit_source())
            .add_track_with_created_ids("Keys", TrackKind::Instrument)
            .unwrap();
        let clip = core
            .application(&storage, commit_source())
            .create_musical_midi_clip_with_created_ids(
                &track.session.arrangement.tracks[0].id,
                "1:1".parse().unwrap(),
                "5:1".parse().unwrap(),
                None,
            )
            .unwrap();
        let clip_id = clip.session.arrangement.midi_clips[0].id.clone();
        let inserted = core
            .application(&storage, commit_source())
            .insert_musical_notes_with_created_ids(
                &clip_id,
                false,
                vec![MusicalMidiNoteInput {
                    lyric: Some("き".into()),
                    pitch: "C4".parse().unwrap(),
                    position: "2:1".parse().unwrap(),
                    duration: "1/4".parse().unwrap(),
                    velocity: Some(90),
                    channel: Some(2),
                }],
            )
            .unwrap();
        let note_id = inserted.session.arrangement.midi_clips[0].notes[0]
            .id
            .clone();

        let listed = core
            .application(&storage, commit_source())
            .list_musical_notes(MusicalNoteListRequest {
                scope: MusicalNoteScope {
                    clip_id: Some(clip_id.clone()),
                    track_id: None,
                },
                start: Some("2:1+1/8".parse().unwrap()),
                end: Some("2:1+1/4".parse().unwrap()),
                include_ids: true,
                raw: false,
            })
            .unwrap();
        assert_eq!(listed.count, 1);
        let MusicalNoteListNoteView::Musical(note) = &listed.clips[0].notes[0] else {
            panic!("expected musical note view");
        };
        assert_eq!(note.position.to_string(), "2:1");
        assert_eq!(note.duration.to_string(), "1/4");
        assert_eq!(note.channel, 2);
        assert_eq!(note.lyric.as_deref(), Some("き"));
        let raw = core
            .application(&storage, commit_source())
            .list_musical_notes(MusicalNoteListRequest {
                scope: MusicalNoteScope {
                    clip_id: Some(clip_id.clone()),
                    track_id: None,
                },
                start: None,
                end: None,
                include_ids: true,
                raw: true,
            })
            .unwrap();
        let MusicalNoteListNoteView::Raw(note) = &raw.clips[0].notes[0] else {
            panic!("expected raw note view");
        };
        assert_eq!(note.lyric.as_deref(), Some("き"));

        core.application(&storage, commit_source())
            .update_musical_note(
                &clip_id,
                &note_id,
                MusicalMidiNotePatch {
                    position: Some("3:1".parse().unwrap()),
                    duration: Some("1/2".parse().unwrap()),
                    ..MusicalMidiNotePatch::default()
                },
            )
            .unwrap();
        core.application(&storage, commit_source())
            .resize_musical_midi_clip(&clip_id, Some("1:2".parse().unwrap()), None)
            .unwrap();

        let fetched = core
            .application(&storage, commit_source())
            .get_musical_note(&clip_id, &note_id)
            .unwrap();
        assert_eq!(fetched.position.to_string(), "3:1");
        assert_eq!(fetched.duration.to_string(), "1/2");
        assert_eq!(fetched.lyric.as_deref(), Some("き"));
        for lyric in [Some(Some("み".into())), Some(None)] {
            core.application(&storage, commit_source())
                .update_musical_note(
                    &clip_id,
                    &note_id,
                    MusicalMidiNotePatch {
                        lyric: lyric.clone(),
                        ..Default::default()
                    },
                )
                .unwrap();
            let fetched = core
                .application(&storage, commit_source())
                .get_musical_note(&clip_id, &note_id)
                .unwrap();
            assert_eq!(fetched.lyric, lyric.unwrap());
        }
        core.application(&storage, commit_source())
            .remove_musical_note(&clip_id, &note_id)
            .unwrap();
        assert!(
            core.application(&storage, commit_source())
                .get_musical_note(&clip_id, &note_id)
                .is_err()
        );
    }

    fn track_with_notes() -> (MemoryStorage, AppCore, TrackId, ClipId, ClipId) {
        let storage = MemoryStorage::default();
        let mut core = app_core(CreativeSession::new(1));
        let track_id = core
            .application(&storage, commit_source())
            .add_track_with_created_ids("Drums", TrackKind::Instrument)
            .unwrap()
            .session
            .arrangement
            .tracks[0]
            .id
            .clone();
        let first_clip = core
            .application(&storage, commit_source())
            .create_musical_midi_clip_with_created_ids(
                &track_id,
                "1:1".parse().unwrap(),
                "5:1".parse().unwrap(),
                None,
            )
            .unwrap()
            .session
            .arrangement
            .midi_clips[0]
            .id
            .clone();
        let second_clip = core
            .application(&storage, commit_source())
            .create_musical_midi_clip_with_created_ids(
                &track_id,
                "5:1".parse().unwrap(),
                "9:1".parse().unwrap(),
                None,
            )
            .unwrap()
            .session
            .arrangement
            .midi_clips
            .iter()
            .find(|clip| clip.id != first_clip)
            .unwrap()
            .id
            .clone();
        core.application(&storage, commit_source())
            .insert_musical_notes_with_created_ids(
                &first_clip,
                false,
                vec![
                    MusicalMidiNoteInput {
                        lyric: None,
                        pitch: "C4".parse().unwrap(),
                        position: "2:1".parse().unwrap(),
                        duration: "1/4".parse().unwrap(),
                        velocity: Some(20),
                        channel: Some(1),
                    },
                    MusicalMidiNoteInput {
                        lyric: None,
                        pitch: "C4".parse().unwrap(),
                        position: "4:4".parse().unwrap(),
                        duration: "1/4".parse().unwrap(),
                        velocity: Some(30),
                        channel: Some(1),
                    },
                ],
            )
            .unwrap();
        core.application(&storage, commit_source())
            .insert_musical_notes_with_created_ids(
                &second_clip,
                false,
                vec![MusicalMidiNoteInput {
                    lyric: None,
                    pitch: "D2".parse().unwrap(),
                    position: "6:1".parse().unwrap(),
                    duration: "1/4".parse().unwrap(),
                    velocity: Some(126),
                    channel: Some(1),
                }],
            )
            .unwrap();

        (storage, core, track_id, first_clip, second_clip)
    }

    #[test]
    fn track_note_queries_are_deterministic() {
        let (_storage, mut core, track_id, _first_clip, second_clip) = track_with_notes();
        let listed = core
            .application(&_storage, commit_source())
            .list_musical_notes(MusicalNoteListRequest {
                scope: MusicalNoteScope {
                    clip_id: None,
                    track_id: Some(track_id.clone()),
                },
                start: Some("5:1".parse().unwrap()),
                end: Some("7:1".parse().unwrap()),
                include_ids: false,
                raw: false,
            })
            .unwrap();
        assert_eq!(listed.count, 1);
        assert_eq!(listed.clips[0].clip_id, second_clip);
        let MusicalNoteListNoteView::Musical(note) = &listed.clips[0].notes[0] else {
            panic!("expected a musical Note");
        };
        assert_eq!(note.id, None);
        assert_eq!(note.pitch.to_string(), "D2");

        let raw = core
            .application(&_storage, commit_source())
            .list_musical_notes(MusicalNoteListRequest {
                scope: MusicalNoteScope {
                    clip_id: Some(second_clip.clone()),
                    track_id: None,
                },
                start: None,
                end: None,
                include_ids: true,
                raw: true,
            })
            .unwrap();
        assert_eq!(raw.timebase.unwrap().ppq, 960);
        assert_eq!(raw.clips[0].start_tick, Some(15_360));
        let MusicalNoteListNoteView::Raw(note) = &raw.clips[0].notes[0] else {
            panic!("expected a raw Note");
        };
        assert_eq!(note.start_tick, 3_840);
        assert_eq!(note.absolute_tick, 19_200);
        assert!(note.id.is_some());

        core.application(&_storage, commit_source())
            .move_midi_clips(vec![crate::domain::MidiClipMove {
                clip_id: second_clip.clone(),
                start_tick: TimelineTick(20_480),
                track_id,
            }])
            .unwrap();
        let moved = core
            .application(&_storage, commit_source())
            .list_musical_notes(MusicalNoteListRequest {
                scope: MusicalNoteScope {
                    clip_id: Some(second_clip),
                    track_id: None,
                },
                start: None,
                end: None,
                include_ids: false,
                raw: true,
            })
            .unwrap();
        let MusicalNoteListNoteView::Raw(note) = &moved.clips[0].notes[0] else {
            panic!("expected a raw Note");
        };
        assert_eq!(note.start_tick, 3_840);
        assert_eq!(note.absolute_tick, 24_320);
    }

    #[test]
    fn musical_note_transform_clamps_velocity_and_is_atomic() {
        let (_storage, mut core, _track_id, first_clip, second_clip) = track_with_notes();
        core.application(&_storage, commit_source())
            .transform_musical_notes(MusicalNoteTransformRequest {
                scope: MusicalNoteScope {
                    clip_id: Some(second_clip.clone()),
                    track_id: None,
                },
                start: Some("5:1".parse().unwrap()),
                end: Some("7:1".parse().unwrap()),
                pitch: Some("D2".parse().unwrap()),
                channel: Some(1),
                timing_offset: Some("+1/48".parse().unwrap()),
                velocity_offset: Some(4),
                transpose_semitones: None,
            })
            .unwrap();
        let transformed = core.canonical_state();
        let transformed_note = &transformed.session.arrangement.midi_clips[1].notes[0];
        assert_eq!(transformed_note.start_tick, TimelineTick(3_920));
        assert_eq!(transformed_note.velocity, 127);

        assert!(
            core.application(&_storage, commit_source())
                .transform_musical_notes(MusicalNoteTransformRequest {
                    scope: MusicalNoteScope {
                        clip_id: Some(first_clip),
                        track_id: None,
                    },
                    start: Some("1:1".parse().unwrap()),
                    end: Some("5:1".parse().unwrap()),
                    pitch: Some("C4".parse().unwrap()),
                    channel: None,
                    timing_offset: Some("+1/48".parse().unwrap()),
                    velocity_offset: None,
                    transpose_semitones: None,
                })
                .is_err()
        );
        let unchanged = core.canonical_state();
        assert_eq!(
            unchanged.session.arrangement.midi_clips[0].notes[1].start_tick,
            TimelineTick(14_400)
        );
    }

    #[test]
    fn musical_note_transform_rejects_noop_and_out_of_range_transpose() {
        let (_storage, mut core, _track_id, _first_clip, second_clip) = track_with_notes();
        let request = |velocity_offset, transpose_semitones| MusicalNoteTransformRequest {
            scope: MusicalNoteScope {
                clip_id: Some(second_clip.clone()),
                track_id: None,
            },
            start: Some("5:1".parse().unwrap()),
            end: Some("7:1".parse().unwrap()),
            pitch: Some("D2".parse().unwrap()),
            channel: Some(1),
            timing_offset: None,
            velocity_offset,
            transpose_semitones,
        };

        let before = core.canonical_state();
        assert!(
            core.application(&_storage, commit_source())
                .transform_musical_notes(request(Some(0), None))
                .is_err()
        );
        assert!(
            core.application(&_storage, commit_source())
                .transform_musical_notes(request(None, Some(0)))
                .is_err()
        );
        assert!(
            core.application(&_storage, commit_source())
                .transform_musical_notes(request(None, Some(i16::MAX)))
                .is_err()
        );
        let after = core.canonical_state();

        assert_eq!(after.sequence, before.sequence);
        assert_eq!(after.session, before.session);
    }

    #[test]
    fn musical_clip_and_region_ranges_require_positive_duration() {
        let storage = MemoryStorage::default();
        let mut core = app_core(CreativeSession::new(1));
        let track = core
            .application(&storage, commit_source())
            .add_track_with_created_ids("Keys", TrackKind::Instrument)
            .unwrap();
        let track_id = track.session.arrangement.tracks[0].id.clone();
        assert!(
            core.application(&storage, commit_source())
                .create_musical_midi_clip_with_created_ids(
                    &track_id,
                    "5:2".parse().unwrap(),
                    "5:1".parse().unwrap(),
                    None,
                )
                .is_err()
        );
        assert!(
            core.application(&storage, commit_source())
                .add_region_with_created_ids(
                    " ".into(),
                    "1:1".parse().unwrap(),
                    "2:1".parse().unwrap()
                )
                .is_err()
        );
        assert!(
            core.application(&storage, commit_source())
                .add_region_with_created_ids(
                    "A'".into(),
                    "1:1".parse().unwrap(),
                    "2:1".parse().unwrap()
                )
                .is_ok()
        );
        let regions = core
            .application(&storage, commit_source())
            .list_regions()
            .unwrap();
        assert_eq!(regions[0].name, "A'");
    }
}
