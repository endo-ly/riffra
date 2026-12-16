//! Score places of the changes between two revisions.

use crate::score::{self, MusicalEvent, ScorePlan};
use crate::score_yaml::export::{ticks, to_quarters};
use riffra_api::output::{ScoreLocation, ScorePosition};
use riffra_core::{Change, ChangeKind, ChangeSubject, CreativeSession, Origin, SongDiff, Track};
use serde_json::Value;
use std::sync::{Arc, Mutex, OnceLock};

type LocatedChange = (Option<ScorePosition>, Option<ScoreLocation>);

/// Locates every change of `diff` in the Score.
///
/// `from_origin` is the origin of the `from` revision; a location is known only
/// for notes of a revision built from the linked Score file. The result holds
/// one entry per change, in the order of [`SongDiff::changes`].
pub(crate) fn locate_changes(
    from: &CreativeSession,
    from_origin: Origin,
    to: &CreativeSession,
    diff: &SongDiff,
) -> Result<Vec<LocatedChange>, String> {
    let to_score = LinkedScore::load(to).map_err(|error| error.to_string())?;
    let from_score = if from_origin == Origin::ScoreFile {
        LinkedScore::load(from).map_err(|error| error.to_string())?
    } else {
        None
    };
    Ok(diff
        .changes
        .iter()
        .map(|change| {
            let position = to_score
                .as_ref()
                .and_then(|score| position_of(score.plan(), change.range.start_tick, diff.ppq));
            let location = from_score
                .as_ref()
                .and_then(|score| location_of(score.plan(), from, to, change, diff.ppq));
            (position, location)
        })
        .collect())
}

/// Returns where a tick of `session` falls in its Score form.
pub fn position_of_tick(
    session: &CreativeSession,
    tick: u64,
) -> Result<Option<ScorePosition>, CompileError> {
    let Some(score) = LinkedScore::load(session)? else {
        return Ok(None);
    };
    Ok(position_of(
        score.plan(),
        tick,
        session.arrangement.timebase.ppq,
    ))
}

/// Returns where a tick of the diff falls in a compiled Score.
fn position_of(plan: &ScorePlan, tick: u64, diff_ppq: u32) -> Option<ScorePosition> {
    let (section, occurrence, bar, step) = score::tick_position(
        plan_tick(tick, diff_ppq, plan)?,
        &plan.sections,
        plan.ticks_per_beat,
    )?;
    Some(ScorePosition {
        section,
        occurrence,
        bar,
        step,
    })
}

/// Returns the Score token that wrote a removed or modified note.
fn location_of(
    plan: &ScorePlan,
    from: &CreativeSession,
    to: &CreativeSession,
    change: &Change,
    diff_ppq: u32,
) -> Option<ScoreLocation> {
    if !matches!(change.kind, ChangeKind::Removed | ChangeKind::Modified) {
        return None;
    }
    let ChangeSubject::Note {
        track_id,
        before: Some(before),
        ..
    } = &change.subject
    else {
        return None;
    };
    let score_id = from_track(from, to, track_id)?
        .score_instrument
        .as_deref()?;
    let kit = score_id.strip_prefix("kit:");
    let tick = plan_tick(before.start_tick, diff_ppq, plan)?;
    let source = plan
        .lanes
        .iter()
        .filter(|lane| match kit {
            Some(kit_id) => plan.kit_members.get(&lane.id).map(String::as_str) == Some(kit_id),
            None => {
                lane.id == score_id
                    || plan.kit_members.get(&lane.id).map(String::as_str) == Some(score_id)
            }
        })
        .flat_map(|lane| lane.pattern.events.iter().zip(&lane.sources))
        .find_map(|(event, source)| match event {
            MusicalEvent::Note {
                tick: start, note, ..
            } if *start == tick && *note == before.pitch => Some(source),
            _ => None,
        })?;
    let uses = plan
        .lanes
        .iter()
        .flat_map(|lane| &lane.sources)
        .filter(|candidate| {
            candidate.path == source.path && candidate.token_offset == source.token_offset
        })
        .count();
    Some(ScoreLocation {
        path: source.path.clone(),
        line: source.line,
        column: source.column,
        spelling: source.spelling.clone(),
        uses,
    })
}

/// Converts a tick of the diff to the ticks of a compiled Score.
fn plan_tick(tick: u64, diff_ppq: u32, plan: &ScorePlan) -> Option<u64> {
    ticks(&to_quarters(tick, diff_ppq), u32::from(plan.ticks_per_beat))
}

/// Returns the Track of `from` that a note change belongs to.
///
/// The diff names a paired Track by the id of its `to` Track, so a Track paired
/// by name and kind is reached through the `to` Track of that id.
fn from_track<'a>(
    from: &'a CreativeSession,
    to: &CreativeSession,
    track_id: &riffra_core::TrackId,
) -> Option<&'a Track> {
    let tracks = &from.arrangement.tracks;
    if let Some(track) = tracks.iter().find(|track| track.id == *track_id) {
        return Some(track);
    }
    let paired = to
        .arrangement
        .tracks
        .iter()
        .find(|track| track.id == *track_id)?;
    let mut candidates = tracks
        .iter()
        .filter(|track| track.name == paired.name && track.kind == paired.kind);
    let track = candidates.next()?;
    candidates.next().is_none().then_some(track)
}

/// Number of compiled Score bodies kept for reuse, one per revision of a diff.
const CACHED_SCORES: usize = 2;

type LinkedCache = Mutex<Vec<(Arc<str>, Arc<LinkedScore>)>>;

static LINKED_CACHE: OnceLock<LinkedCache> = OnceLock::new();

fn cache() -> &'static LinkedCache {
    LINKED_CACHE.get_or_init(|| Mutex::new(Vec::new()))
}

/// Original Score declarations the Session cannot reconstruct.
pub struct LinkedScore {
    document: Value,
    plan: score::ScorePlan,
}

/// Why a linked Score document could not be compiled.
pub(crate) type CompileError = score::Error;

impl LinkedScore {
    /// Compiles the Score document the Session is linked to, reusing the
    /// cached compilation when the Score YAML text is unchanged.
    ///
    /// # Errors
    ///
    /// Returns the syntax or validation error of the linked Score YAML.
    pub fn load(session: &CreativeSession) -> Result<Option<Arc<Self>>, CompileError> {
        let Some(source) = session.score_source.as_ref() else {
            return Ok(None);
        };
        load_yaml(&source.yaml).map(Some)
    }

    /// Returns the Score form occurrence matching one section start.
    pub fn occurrence(&self, name: &str, start_tick: u64, ppq: u32) -> Option<&score::Occurrence> {
        self.plan.sections.iter().find(|occurrence| {
            occurrence.section == name
                && ticks(
                    &to_quarters(occurrence.start_tick, u32::from(self.plan.ticks_per_beat)),
                    ppq,
                ) == Some(start_tick)
        })
    }

    /// Returns a raw Score field, following no inheritance.
    pub(crate) fn field(&self, path: &[&str]) -> Option<&Value> {
        let mut value = &self.document;
        for key in path {
            value = value.get(key)?;
        }
        Some(value)
    }

    /// Returns the compiled Score plan.
    pub fn plan(&self) -> &score::ScorePlan {
        &self.plan
    }
}

fn load_yaml(yaml: &str) -> Result<Arc<LinkedScore>, CompileError> {
    if let Ok(mut guard) = cache().lock()
        && let Some(index) = guard.iter().position(|(text, _)| &**text == yaml)
    {
        let cached = guard.remove(index);
        let linked = Arc::clone(&cached.1);
        guard.insert(0, cached);
        return Ok(linked);
    }
    let (document, plan) = score::compile_with_document(yaml)?;
    let linked = Arc::new(LinkedScore { document, plan });
    if let Ok(mut guard) = cache().lock() {
        guard.insert(0, (Arc::from(yaml), Arc::clone(&linked)));
        guard.truncate(CACHED_SCORES);
    }
    Ok(linked)
}

/// Compares two revisions of one Project and places every change in the
/// Score of the `to` revision.
///
/// # Errors
/// Returns an error when the canonical diff or the Score location mapping fails.
pub fn history_diff(
    from: riffra_core::RevisionMeta,
    from_session: &riffra_core::CreativeSession,
    to: riffra_core::RevisionMeta,
    to_session: &riffra_core::CreativeSession,
) -> Result<riffra_api::output::HistoryDiff, String> {
    let diff =
        riffra_core::diff_songs(from_session, to_session).map_err(|error| error.to_string())?;
    let changes = locate_changes(from_session, from.origin, to_session, &diff)?
        .into_iter()
        .zip(diff.changes)
        .map(
            |((position, location), change)| riffra_api::output::LocatedChange {
                change,
                position,
                location,
            },
        )
        .collect();
    Ok(riffra_api::output::HistoryDiff {
        from,
        to,
        ppq: diff.ppq,
        changes,
        groups: diff.groups,
    })
}

/// Compares a Score rebuild of `previous` with the revision it produced,
/// when `previous` held changes the Score file did not have.
///
/// # Errors
/// Returns an error when the canonical diff or the Score location mapping fails.
pub fn residual_history_diff(
    previous: &riffra_core::CanonicalState,
    rebuilt: &riffra_core::CanonicalState,
) -> Result<Option<riffra_api::output::HistoryDiff>, String> {
    if !previous.history.unreflected {
        return Ok(None);
    }
    history_diff(
        previous.history.head.clone(),
        &previous.session,
        rebuilt.history.head.clone(),
        &rebuilt.session,
    )
    .map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;
    use riffra_core::{
        MidiClip, MidiNote, ScoreSource, TimeSignatureChange, TimelineTick, diff_songs,
    };
    use std::collections::BTreeMap;
    use std::sync::Arc;

    /// Two occurrences of one section, each performing the shared melody.
    const SHARED: &str = "\
meta: {title: Locate, bpm: 120, meter: 4/4, tuning: 12edo, gate: 1}
form:
  - {section: verse, bars: 1, tonic: C, scale: ionian}
  - {section: verse, bars: 1, tonic: C, scale: ionian}
sections:
  verse: {parts: {main: {instrument: lead, phrase: theme}}}
phrases:
  theme: [\"1 - - - - - - - 3 - - - - - - -\"]
instruments:
  lead: {external: true}
";

    /// An inline part phrase holding one chord token.
    const INLINE_CHORD: &str = "\
meta: {title: Inline, bpm: 120, meter: 4/4, gate: 1}
form:
  - {section: verse, bars: 1, tonic: C}
sections:
  verse:
    parts:
      main:
        instrument: lead
        phrase: [\"(1 3 5):16\"]
instruments:
  lead: {external: true}
";

    /// One kit whose member is triggered on the second beat of the bar.
    const KIT: &str = "\
meta: {title: Kit, bpm: 120, meter: 4/4, tuning: 12edo, gate: 1}
form:
  - {section: verse, bars: 1, tonic: C, scale: ionian}
sections:
  verse: {events: [{kind: hit, instrument: kick, at: {bar: 1, step: 5}}]}
kits:
  drums: {source: {vst3: {plugin: drum-kit}}}
instruments:
  kick: {kit: drums, trigger_note_midi: 36}
";

    fn note(pitch: u8, start_tick: u64) -> MidiNote {
        MidiNote {
            lyric: None,
            id: format!("note:{start_tick}"),
            note: pitch,
            start_tick: TimelineTick(start_tick),
            duration_ticks: 120,
            velocity: 100,
            channel: 1,
        }
    }

    /// A session linked to `yaml`, with one Score-owned Track and its notes.
    fn session(yaml: &str, score_instrument: &str, notes: Vec<MidiNote>) -> CreativeSession {
        let plan = score::compile(yaml).expect("score compiles");
        let mut session = CreativeSession::new(1);
        session.arrangement.timebase.ppq = u32::from(plan.ticks_per_beat);
        session.score_source = Some(ScoreSource {
            file_name: "score.yaml".into(),
            yaml: Arc::from(yaml),
            path: None,
            bindings: BTreeMap::new(),
            production_inputs: BTreeMap::new(),
        });
        let mut track = Track::instrument("score:track:1".try_into().unwrap(), "Lead".into());
        track.score_instrument = Some(score_instrument.into());
        session.arrangement.tracks.push(track);
        session.arrangement.midi_clips.push(MidiClip {
            id: "clip:1".try_into().unwrap(),
            name: "Lead".into(),
            track_id: "score:track:1".try_into().unwrap(),
            asset_id: None,
            start_tick: TimelineTick(0),
            duration_ticks: 16 * u64::from(plan.ticks_per_beat),
            notes,
            events: Vec::new(),
            instrument_control_events: Vec::new(),
            muted: false,
            loop_enabled: false,
            recording_take_id: None,
        });
        session
    }

    /// The four notes the shared melody performs.
    fn shared_notes(ticks_per_beat: u16) -> Vec<MidiNote> {
        let beat = u64::from(ticks_per_beat);
        vec![
            note(60, 0),
            note(64, 2 * beat),
            note(60, 4 * beat),
            note(64, 6 * beat),
        ]
    }

    #[test]
    fn a_note_of_a_shared_melody_is_located_on_every_use() {
        let plan = score::compile(SHARED).expect("score compiles");
        let from = session(SHARED, "lead", shared_notes(plan.ticks_per_beat));
        let mut to = from.clone();
        to.arrangement.midi_clips[0].notes[3].velocity = 90;

        let located = locate_changes(
            &from,
            Origin::ScoreFile,
            &to,
            &diff_songs(&from, &to).unwrap(),
        )
        .unwrap();

        assert_eq!(
            located,
            vec![(
                Some(ScorePosition {
                    section: "verse".into(),
                    occurrence: 2,
                    bar: 1,
                    step: "1".into(),
                }),
                Some(ScoreLocation {
                    path: "phrases.theme[0]".into(),
                    line: 8,
                    column: 28,
                    spelling: Some("3".into()),
                    uses: 2,
                }),
            )]
        );
    }

    #[test]
    fn a_note_of_a_kit_member_is_located_from_the_kit_track() {
        // The Project runs at twice the resolution of the Score.
        let plan = score::compile(KIT).expect("score compiles");
        let mut from = session(
            KIT,
            "kit:drums",
            vec![note(36, 2 * u64::from(plan.ticks_per_beat))],
        );
        from.arrangement.timebase.ppq = 2 * u32::from(plan.ticks_per_beat);
        let mut to = from.clone();
        to.arrangement.midi_clips[0].notes[0].velocity = 90;

        let located = locate_changes(
            &from,
            Origin::ScoreFile,
            &to,
            &diff_songs(&from, &to).unwrap(),
        )
        .unwrap();

        assert_eq!(
            located,
            vec![(
                Some(ScorePosition {
                    section: "verse".into(),
                    occurrence: 1,
                    bar: 1,
                    step: "1".into(),
                }),
                Some(ScoreLocation {
                    path: "sections.verse.events[0]".into(),
                    line: 5,
                    column: 20,
                    spelling: None,
                    uses: 1,
                }),
            )]
        );
    }

    #[test]
    fn a_note_of_an_inline_chord_is_located_in_the_part_phrase() {
        score::compile(INLINE_CHORD).expect("score compiles");
        let from = session(
            INLINE_CHORD,
            "lead",
            vec![note(60, 0), note(64, 0), note(67, 0)],
        );
        let mut to = from.clone();
        to.arrangement.midi_clips[0].notes[2].velocity = 90;

        let located = locate_changes(
            &from,
            Origin::ScoreFile,
            &to,
            &diff_songs(&from, &to).unwrap(),
        )
        .unwrap();

        assert_eq!(
            located[0].1,
            Some(ScoreLocation {
                path: "sections.verse.parts.main.phrase[0]".into(),
                line: 9,
                column: 19,
                spelling: Some("(1 3 5)".into()),
                uses: 3,
            })
        );
    }

    #[test]
    fn a_note_of_a_track_paired_by_name_is_located_on_the_from_track() {
        let plan = score::compile(SHARED).expect("score compiles");
        let from = session(SHARED, "lead", shared_notes(plan.ticks_per_beat));
        let mut to = from.clone();
        to.arrangement.tracks[0].id = "track:lead".try_into().unwrap();
        to.arrangement.midi_clips[0].track_id = "track:lead".try_into().unwrap();
        to.arrangement.midi_clips[0].notes[3].velocity = 90;

        let located = locate_changes(
            &from,
            Origin::ScoreFile,
            &to,
            &diff_songs(&from, &to).unwrap(),
        )
        .unwrap();

        assert_eq!(
            located[0].1,
            Some(ScoreLocation {
                path: "phrases.theme[0]".into(),
                line: 8,
                column: 28,
                spelling: Some("3".into()),
                uses: 2,
            })
        );
    }

    #[test]
    fn a_position_follows_the_score_form_when_the_timebase_differs() {
        let plan = score::compile(SHARED).expect("score compiles");
        let beat = u64::from(plan.ticks_per_beat);
        let mut from = session(SHARED, "lead", vec![note(60, 0), note(64, 3 * beat)]);
        from.arrangement.timebase.time_signature_changes = vec![TimeSignatureChange {
            tick: 0,
            numerator: 3,
            denominator: 4,
        }];
        let mut to = from.clone();
        to.arrangement.midi_clips[0].notes[1].velocity = 90;

        let located = locate_changes(
            &from,
            Origin::ScoreFile,
            &to,
            &diff_songs(&from, &to).unwrap(),
        )
        .unwrap();

        assert_eq!(
            located[0].0,
            Some(ScorePosition {
                section: "verse".into(),
                occurrence: 1,
                bar: 1,
                step: "13".into(),
            })
        );
    }

    #[test]
    fn a_location_is_omitted_without_a_score_origin_or_for_an_added_note() {
        let plan = score::compile(SHARED).expect("score compiles");
        let from = session(SHARED, "lead", shared_notes(plan.ticks_per_beat));
        let mut modified = from.clone();
        modified.arrangement.midi_clips[0].notes[3].velocity = 90;
        let mut added = from.clone();
        added.arrangement.midi_clips[0]
            .notes
            .push(note(72, 5 * u64::from(plan.ticks_per_beat)));

        let not_from_score = locate_changes(
            &from,
            Origin::Person,
            &modified,
            &diff_songs(&from, &modified).unwrap(),
        )
        .unwrap();
        let added_note = locate_changes(
            &from,
            Origin::ScoreFile,
            &added,
            &diff_songs(&from, &added).unwrap(),
        )
        .unwrap();

        assert!(not_from_score[0].0.is_some());
        assert_eq!(not_from_score[0].1, None);
        assert!(added_note[0].0.is_some());
        assert_eq!(added_note[0].1, None);
    }

    #[test]
    fn a_position_is_omitted_outside_the_score_form() {
        let plan = score::compile(SHARED).expect("score compiles");
        let from = session(SHARED, "lead", shared_notes(plan.ticks_per_beat));
        let mut added = from.clone();
        added.arrangement.midi_clips[0]
            .notes
            .push(note(72, 12 * u64::from(plan.ticks_per_beat)));

        let located = locate_changes(
            &from,
            Origin::ScoreFile,
            &added,
            &diff_songs(&from, &added).unwrap(),
        )
        .unwrap();

        assert_eq!(located[0].0, None);
    }
}
