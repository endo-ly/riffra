//! Chord segmentation, roman-numeral naming, and note-level harmony meaning.

use super::{VisualKey, VisualNote, VisualSection, chord_name};
use crate::score::syntax;
use riffra_core::{CreativeSession, HarmonyChord, HarmonyEvent, MusicalNoteName, ProjectTimebase};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// A chord sounding over a non-overlapping range of the arrangement.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct VisualChord {
    pub start_sec: f64,
    pub end_sec: f64,
    pub symbol: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub degree: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub root_pc: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub bass_pc: Option<u8>,
    pub tones_pc: Vec<u8>,
    #[serde(skip)]
    #[ts(skip)]
    pub(crate) start_tick: u64,
    #[serde(skip)]
    #[ts(skip)]
    pub(crate) end_tick: u64,
}

/// The role a note plays in the chord sounding when it starts.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum ChordRole {
    Root,
    ChordTone,
    Tension,
    NonChord,
}

/// Semitone distance from the tonic to its scale degree.
const DEGREES: [&str; 12] = [
    "I", "bII", "II", "bIII", "III", "IV", "#IV", "V", "bVI", "VI", "bVII", "VII",
];

/// Scale degrees of the seven note letters.
const ROMAN: [&str; 7] = ["I", "II", "III", "IV", "V", "VI", "VII"];

/// Cuts the harmony events into the chord sequence the arrangement actually sounds.
pub(super) fn chords(
    session: &CreativeSession,
    sections: &[VisualSection],
    timebase: &ProjectTimebase,
) -> Vec<VisualChord> {
    let events = &session.arrangement.harmony_events;
    let mut boundaries: Vec<u64> = events
        .iter()
        .flat_map(|event| [event.start_tick.0, event.end_tick.0])
        .collect();
    boundaries.sort_unstable();
    boundaries.dedup();
    let mut spans: Vec<(u64, u64, &HarmonyEvent)> = Vec::new();
    for pair in boundaries.windows(2) {
        let (start, end) = (pair[0], pair[1]);
        let sounding = events
            .iter()
            .filter(|event| event.start_tick.0 <= start && end <= event.end_tick.0)
            .max_by(|left, right| {
                left.start_tick
                    .0
                    .cmp(&right.start_tick.0)
                    .then_with(|| right.id.cmp(&left.id))
            });
        match (sounding, spans.last_mut()) {
            (Some(event), Some(last)) if last.2.id == event.id => last.1 = end,
            (Some(event), _) => spans.push((start, end, event)),
            (None, _) => {}
        }
    }
    spans
        .into_iter()
        .map(|(start, end, event)| chord(start, end, event, sections, timebase))
        .collect()
}

fn chord(
    start_tick: u64,
    end_tick: u64,
    event: &HarmonyEvent,
    sections: &[VisualSection],
    timebase: &ProjectTimebase,
) -> VisualChord {
    let harmony = &event.chord;
    let tones_pc = pitch_classes(harmony);
    let (degree, symbol) = naming(harmony, &tones_pc, sections, start_tick);
    VisualChord {
        start_sec: timebase.ticks_to_seconds(start_tick),
        end_sec: timebase.ticks_to_seconds(end_tick),
        symbol,
        degree,
        root_pc: harmony.root.map(|root| root.pitch_class()),
        bass_pc: harmony.bass.map(|bass| bass.pitch_class()),
        tones_pc,
        start_tick,
        end_tick,
    }
}

/// Returns a chord's distinct pitch classes in ascending order.
fn pitch_classes(chord: &HarmonyChord) -> Vec<u8> {
    let mut pitch_classes = chord
        .tones
        .iter()
        .map(|tone| tone.pitch_class())
        .collect::<Vec<_>>();
    pitch_classes.sort_unstable();
    pitch_classes.dedup();
    pitch_classes
}

/// Returns the roman-numeral degree and the absolute symbol of one chord.
///
/// A chord named in Score or chord-symbol notation is renamed with the
/// conventional quality read from its pitch classes, so both inputs read
/// alike. A free label and a chord without a root keep their own name and no
/// degree.
fn naming(
    chord: &HarmonyChord,
    tones_pc: &[u8],
    sections: &[VisualSection],
    start_tick: u64,
) -> (Option<String>, String) {
    let key = sections
        .iter()
        .find(|section| section.start_tick <= start_tick && start_tick < section.end_tick)
        .and_then(|section| section.key.as_ref());
    let Some((root_pc, spelling)) = chord
        .root
        .and_then(|root| Some((root.pitch_class(), spelling(chord, root, key)?)))
    else {
        return (None, chord.name.clone());
    };
    let quality = chord_name::quality(root_pc, tones_pc);
    let symbol = with_bass(format!("{}{quality}", spelling.root), spelling.bass);
    let degree = spelling
        .degree
        .map(|(root, bass)| with_bass(format!("{root}{quality}"), bass));
    (degree, symbol)
}

/// The letters and roman numerals a chord's root and bass are written with.
struct Spelling {
    root: String,
    bass: Option<String>,
    degree: Option<(String, Option<String>)>,
}

/// Spells a notated chord's root and bass, or returns `None` for a free label.
///
/// Score notation names its root and bass as degrees, so their letters come
/// from the section key. A chord symbol keeps the letters it was written with,
/// and its bass only when it differs from the root.
fn spelling(
    chord: &HarmonyChord,
    root: MusicalNoteName,
    key: Option<&VisualKey>,
) -> Option<Spelling> {
    if let Ok(Some(parsed)) = syntax::chord(&chord.name) {
        let (root_token, rest) = chord.name.split_once(':')?;
        let tonic = key.and_then(|key| MusicalNoteName::new(&key.tonic).ok());
        let letter = |step: u8, semitones: i32, stored: Option<MusicalNoteName>| {
            tonic
                .and_then(|tonic| {
                    let semitones = u8::try_from(semitones.rem_euclid(12)).ok()?;
                    MusicalNoteName::from_interval(tonic, step, semitones).ok()
                })
                .or(stored)
                .map(|note| note.to_string())
        };
        let (bass, bass_degree) = match rest.split_once('/') {
            Some((_, token)) => (
                Some(letter(parsed.bass_step, parsed.bass, chord.bass)?),
                Some(roman(token)?),
            ),
            None => (None, None),
        };
        return Some(Spelling {
            root: letter(parsed.root_step, parsed.root, Some(root))?,
            bass,
            degree: Some((roman(root_token)?, bass_degree)),
        });
    }
    HarmonyChord::resolve(&chord.name).ok()?;
    let bass = chord
        .bass
        .filter(|bass| bass.pitch_class() != root.pitch_class());
    let degree = key.and_then(|key| key.tonic_pc).map(|tonic_pc| {
        let tonic_pc = i32::from(tonic_pc);
        let above = |note: MusicalNoteName| {
            degrees_above(i32::from(note.pitch_class()), tonic_pc).to_owned()
        };
        (above(root), bass.map(above))
    });
    Some(Spelling {
        root: root.to_string(),
        bass: bass.map(|bass| bass.to_string()),
        degree,
    })
}

fn with_bass(mut name: String, bass: Option<String>) -> String {
    if let Some(bass) = bass {
        name.push('/');
        name.push_str(&bass);
    }
    name
}

/// Turns a Score degree token into a roman numeral, keeping its accidentals.
fn roman(token: &str) -> Option<String> {
    let mut chars = token.chars();
    let mut roman = String::new();
    for character in chars.by_ref() {
        match character {
            'b' | '#' => roman.push(character),
            '1'..='7' => {
                roman.push_str(ROMAN[usize::from(character as u8 - b'1')]);
                return Some(roman);
            }
            _ => return None,
        }
    }
    None
}

fn degrees_above(pitch_class: i32, tonic_pc: i32) -> &'static str {
    DEGREES[usize::try_from((pitch_class - tonic_pc).rem_euclid(12)).expect("a pitch class index")]
}

/// Returns the role of a note in the chord sounding when the note starts.
pub(super) fn chord_role(midi: u8, start_tick: u64, chords: &[VisualChord]) -> Option<ChordRole> {
    let index = chords
        .partition_point(|chord| chord.start_tick <= start_tick)
        .checked_sub(1)?;
    let chord = &chords[index];
    (start_tick < chord.end_tick).then(|| chord.role(midi % 12))
}

impl VisualChord {
    fn role(&self, pitch_class: u8) -> ChordRole {
        let sounding = self.tones_pc.contains(&pitch_class);
        let Some(root_pc) = self.root_pc else {
            return if sounding {
                ChordRole::ChordTone
            } else {
                ChordRole::NonChord
            };
        };
        if pitch_class == root_pc {
            return ChordRole::Root;
        }
        if !sounding {
            return ChordRole::NonChord;
        }
        let interval = (12 + pitch_class - root_pc) % 12;
        let mut intervals_mask: u16 = 0;
        for &tone in &self.tones_pc {
            intervals_mask |= 1_u16 << ((12 + tone - root_pc) % 12);
        }
        let has = |semitones: u8| (intervals_mask & (1_u16 << semitones)) != 0;
        match interval {
            3 | 4 | 7 | 10 | 11 => ChordRole::ChordTone,
            6 | 8 if has(7) => ChordRole::Tension,
            6 | 8 => ChordRole::ChordTone,
            9 if has(10) || has(11) => ChordRole::Tension,
            9 => ChordRole::ChordTone,
            _ => ChordRole::Tension,
        }
    }
}

/// Marks the notes that no other note sounding with them is higher than.
pub(super) fn mark_top(notes: &mut [VisualNote]) {
    if notes.is_empty() {
        return;
    }
    let mut order: Vec<usize> = (0..notes.len()).collect();
    order.sort_by_key(|&index| notes[index].start_tick);

    let mut active: Vec<(u64, u8)> = Vec::new();
    let mut cursor = 0;
    while cursor < order.len() {
        let tick = notes[order[cursor]].start_tick;
        let mut group_end = cursor + 1;
        while group_end < order.len() && notes[order[group_end]].start_tick == tick {
            group_end += 1;
        }

        active.retain(|&(end_tick, _)| end_tick > tick);
        for &index in &order[cursor..group_end] {
            let note = &notes[index];
            if note.end_tick > tick {
                active.push((note.end_tick, note.midi));
            }
        }

        let highest = active.iter().map(|&(_, midi)| midi).max();
        for &index in &order[cursor..group_end] {
            notes[index].top = highest.is_none_or(|top_midi| notes[index].midi >= top_midi);
        }

        cursor = group_end;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use riffra_core::{HarmonyChord, MusicalNoteName, TimelineTick};

    fn chord(tones: &[&str], root: Option<&str>, bass: Option<&str>, name: &str) -> HarmonyChord {
        HarmonyChord::from_explicit(
            tones
                .iter()
                .map(|tone| MusicalNoteName::new(tone).unwrap())
                .collect(),
            root.map(|root| MusicalNoteName::new(root).unwrap()),
            bass.map(|bass| MusicalNoteName::new(bass).unwrap()),
            Some(name.into()),
        )
        .unwrap()
    }

    fn named(chord: &HarmonyChord, sections: &[VisualSection]) -> (Option<String>, String) {
        naming(chord, &pitch_classes(chord), sections, 0)
    }

    fn event(id: &str, start: u64, end: u64, chord: HarmonyChord) -> HarmonyEvent {
        HarmonyEvent {
            id: id.into(),
            start_tick: TimelineTick(start),
            end_tick: TimelineTick(end),
            chord,
        }
    }

    fn session(events: Vec<HarmonyEvent>) -> CreativeSession {
        let mut session = CreativeSession::new(0);
        session.arrangement.harmony_events = events;
        session
    }

    fn section(name: &str, start_tick: u64, end_tick: u64, tonic: &str) -> VisualSection {
        VisualSection {
            name: name.into(),
            occurrence: 1,
            start_sec: 0.0,
            end_sec: 0.0,
            key: Some(super::super::VisualKey {
                tonic: tonic.into(),
                scale: Some("ionian".into()),
                tonic_pc: MusicalNoteName::new(tonic).ok().map(|n| n.pitch_class()),
                scale_pcs: Vec::new(),
            }),
            start_tick,
            end_tick,
        }
    }

    fn note(id: &str, midi: u8, start_tick: u64, end_tick: u64) -> VisualNote {
        VisualNote {
            start_sec: 0.0,
            end_sec: 0.0,
            midi,
            velocity: 100,
            chord_role: None,
            top: false,
            lyric: None,
            id: id.into(),
            start_tick,
            end_tick,
            channel: 1,
            source_midi: midi,
        }
    }

    #[test]
    fn overlapping_events_are_cut_into_the_latest_start_and_named_by_their_notation() {
        // Arrange
        let key = [section("verse", 0, 3840, "F")];
        let session = session(vec![
            event("b", 0, 1920, chord(&["G", "B", "D"], Some("G"), None, "G")),
            event(
                "a",
                0,
                2880,
                chord(&["Bb", "D", "F", "A"], Some("Bb"), Some("C"), "4:maj7/5"),
            ),
            event(
                "c",
                960,
                2880,
                chord(&["D", "F", "A", "C", "E"], Some("D"), Some("F"), "Dm9/F"),
            ),
        ]);

        // Act
        let keyed = chords(&session, &key, &ProjectTimebase::default());
        let unkeyed = chords(&session, &[], &ProjectTimebase::default());

        // Assert
        assert_eq!(
            keyed
                .iter()
                .map(|chord| (
                    chord.start_tick,
                    chord.end_tick,
                    chord.degree.as_deref(),
                    chord.symbol.as_str()
                ))
                .collect::<Vec<_>>(),
            [
                (0, 960, Some("IVmaj7/V"), "Bbmaj7/C"),
                (960, 2880, Some("VIm7(9)/I"), "Dm7(9)/F"),
            ]
        );
        assert_eq!(
            unkeyed
                .iter()
                .map(|chord| (chord.degree.as_deref(), chord.symbol.as_str()))
                .collect::<Vec<_>>(),
            [(Some("IVmaj7/V"), "Bbmaj7/C"), (None, "Dm7(9)/F")]
        );
    }

    #[test]
    fn symbol_input_and_score_notation_share_one_conventional_quality() {
        // Arrange
        let key = [section("verse", 0, 3840, "C")];
        let typed = chord(&["Ab", "C", "E"], Some("Ab"), Some("Bb"), "Ab+/Bb");
        let scored = chord(&["Ab", "C", "E"], Some("Ab"), Some("Bb"), "b6:aug/b7");

        // Act
        let named = [named(&typed, &key), named(&scored, &key)];

        // Assert
        for (degree, symbol) in named {
            assert_eq!(
                (degree.as_deref(), symbol.as_str()),
                (Some("bVIaug/bVII"), "Abaug/Bb")
            );
        }
    }

    #[test]
    fn chords_stored_with_pitch_class_spellings_are_spelled_for_the_key() {
        // Arrange
        let key = [section("verse", 0, 3840, "Db")];
        let scored = chord(&["G#", "C#", "D#", "F#"], Some("G#"), Some("G#"), "5:7sus4");
        let typed = chord(&["G", "A#", "C#", "F"], Some("G"), Some("G"), "Gm7b5");

        // Act
        let named = [named(&scored, &key), named(&typed, &key)];

        // Assert
        assert_eq!(
            named
                .iter()
                .map(|(degree, symbol)| (degree.as_deref(), symbol.as_str()))
                .collect::<Vec<_>>(),
            [(Some("V7sus4"), "Ab7sus4"), (Some("#IVm7(b5)"), "Gm7(b5)")]
        );
    }

    #[test]
    fn a_bare_major_quality_is_omitted_and_rootless_or_labeled_chords_keep_their_name() {
        // Act
        let (degree, symbol) = named(&chord(&["C", "E", "G"], Some("C"), None, "1:maj"), &[]);
        let rootless = named(&chord(&["C", "E", "G"], None, None, "C E G"), &[]);
        let labeled = named(
            &chord(&["A", "B", "D#", "G"], Some("A"), Some("A"), "A Blk"),
            &[section("verse", 0, 3840, "C")],
        );

        // Assert
        assert_eq!((degree.as_deref(), symbol.as_str()), (Some("I"), "C"));
        assert_eq!((rootless.0, rootless.1.as_str()), (None, "C E G"));
        assert_eq!((labeled.0, labeled.1.as_str()), (None, "A Blk"));
    }

    fn role(tones: &[&str], root: Option<&str>, pitch_class: u8) -> ChordRole {
        let session = session(vec![event("a", 0, 960, chord(tones, root, None, "test"))]);
        let chords = chords(&session, &[], &ProjectTimebase::default());
        chord_role(60 + pitch_class, 0, &chords).expect("the note starts inside the chord")
    }

    #[test]
    fn chord_roles_follow_the_interval_table() {
        // Arrange
        let cases: [(&[&str], Option<&str>, u8, ChordRole); 14] = [
            (&["C", "E", "G", "B", "F#"], Some("C"), 0, ChordRole::Root),
            (
                &["C", "E", "G", "B", "F#"],
                Some("C"),
                4,
                ChordRole::ChordTone,
            ),
            (
                &["C", "E", "G", "B", "F#"],
                Some("C"),
                7,
                ChordRole::ChordTone,
            ),
            (
                &["C", "E", "G", "B", "F#"],
                Some("C"),
                11,
                ChordRole::ChordTone,
            ),
            (
                &["C", "E", "G", "B", "F#"],
                Some("C"),
                6,
                ChordRole::Tension,
            ),
            (
                &["C", "E", "G", "B", "F#"],
                Some("C"),
                9,
                ChordRole::NonChord,
            ),
            (&["C", "E", "Ab", "B"], Some("C"), 8, ChordRole::ChordTone),
            (&["C", "E", "G", "A"], Some("C"), 9, ChordRole::ChordTone),
            (
                &["C", "E", "G", "Bb", "A"],
                Some("C"),
                9,
                ChordRole::Tension,
            ),
            (
                &["C", "E", "G", "Bb", "Db"],
                Some("C"),
                1,
                ChordRole::Tension,
            ),
            (
                &["C", "E", "G", "Bb", "D"],
                Some("C"),
                2,
                ChordRole::Tension,
            ),
            (&["C", "F", "G"], Some("C"), 5, ChordRole::Tension),
            (&["C", "E", "G"], None, 4, ChordRole::ChordTone),
            (&["C", "E", "G"], None, 2, ChordRole::NonChord),
        ];

        // Act / Assert
        for (tones, root, pitch_class, expected) in cases {
            assert_eq!(
                role(tones, root, pitch_class),
                expected,
                "{root:?} {tones:?} {pitch_class}"
            );
        }
    }

    #[test]
    fn the_highest_note_sounding_with_a_held_chord_is_top() {
        // Arrange
        let mut notes = vec![
            note("c", 60, 0, 960),
            note("e", 64, 0, 960),
            note("g", 67, 0, 960),
            note("melody", 72, 480, 960),
        ];

        // Act
        mark_top(&mut notes);

        // Assert
        assert_eq!(
            notes.iter().map(|note| note.top).collect::<Vec<_>>(),
            [false, false, true, true]
        );
    }
}
