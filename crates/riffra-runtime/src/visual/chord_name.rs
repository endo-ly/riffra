//! Conventional chord-quality notation built from a chord's spelled tones.
//!
//! Chords reach the visual snapshot from Score notation and from chord-symbol
//! input, whose stored names differ in style. Naming the quality from the
//! canonical root and tones gives both the same notation: `aug`, `dim`,
//! `m7(b5)`, `mM7`, `sus4`, `add9`, and tensions in parentheses such as
//! `7(b9,#11)`.

use riffra_core::MusicalNoteName;

/// One chord tone, as the interval it forms above the root.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Tone {
    MinorThird,
    MajorThird,
    FlatFifth,
    PerfectFifth,
    SharpFifth,
    DiminishedSeventh,
    MinorSeventh,
    MajorSeventh,
    FlatNinth,
    Ninth,
    SharpNinth,
    Eleventh,
    SharpEleventh,
    FlatThirteenth,
    Thirteenth,
}

/// Returns the conventional quality of a chord, without its root or bass.
///
/// Returns `None` when a tone does not fit any interval this notation names,
/// so the caller can keep the chord's own name.
pub(super) fn quality(root: MusicalNoteName, tones: &[MusicalNoteName]) -> Option<String> {
    let mut set = Vec::new();
    for &tone in tones {
        if let Some(interval) = interval(root, tone)? {
            set.push(interval);
        }
    }
    Some(Quality::new(&set).render())
}

/// Names the interval `tone` forms above `root`; `Some(None)` for the root itself.
fn interval(root: MusicalNoteName, tone: MusicalNoteName) -> Option<Option<Tone>> {
    let semitones = (12 + tone.pitch_class() - root.pitch_class()) % 12;
    let tone = match (tone.letter_steps_above(root), semitones) {
        (0, 0) => return Some(None),
        (1, 1) => Tone::FlatNinth,
        (1, 2) => Tone::Ninth,
        (1, 3) => Tone::SharpNinth,
        (2, 3) => Tone::MinorThird,
        (2, 4) => Tone::MajorThird,
        (3, 5) => Tone::Eleventh,
        (3, 6) => Tone::SharpEleventh,
        (4, 6) => Tone::FlatFifth,
        (4, 7) => Tone::PerfectFifth,
        (4, 8) => Tone::SharpFifth,
        (5, 8) => Tone::FlatThirteenth,
        (5, 9) => Tone::Thirteenth,
        (6, 9) => Tone::DiminishedSeventh,
        (6, 10) => Tone::MinorSeventh,
        (6, 11) => Tone::MajorSeventh,
        _ => return None,
    };
    Some(Some(tone))
}

/// The parts of a chord name, read from its tones.
struct Quality {
    /// `m`, `dim`, `aug`, or empty for a major or suspended triad.
    triad: &'static str,
    /// `6`, `7`, `maj7`, `M7`, or empty.
    seventh: &'static str,
    /// `sus4`, `sus2`, `5`, or empty.
    suspension: &'static str,
    /// An added tone outside the parentheses, such as `add9`.
    addition: &'static str,
    /// Tensions, altered fifths, and omissions, written in parentheses.
    parenthesized: Vec<&'static str>,
}

impl Quality {
    fn new(tones: &[Tone]) -> Self {
        let has = |tone| tones.contains(&tone);
        let mut rest: Vec<Tone> = tones.to_vec();
        let mut take = |tone| {
            let found = rest.contains(&tone);
            rest.retain(|candidate| *candidate != tone);
            found
        };

        let minor = take(Tone::MinorThird);
        let major = take(Tone::MajorThird);
        let third = minor || major;
        let suspension = if third {
            ""
        } else if take(Tone::Eleventh) {
            "sus4"
        } else if take(Tone::Ninth) {
            "sus2"
        } else if has(Tone::PerfectFifth) && tones.len() == 1 {
            "5"
        } else {
            ""
        };

        let diminished_seventh = minor && has(Tone::FlatFifth) && take(Tone::DiminishedSeventh);
        let minor_seventh = take(Tone::MinorSeventh);
        let major_seventh = take(Tone::MajorSeventh);
        let seventh = minor_seventh || major_seventh || diminished_seventh;
        let diminished =
            minor && !has(Tone::PerfectFifth) && !minor_seventh && take(Tone::FlatFifth);
        let augmented = major && !has(Tone::PerfectFifth) && take(Tone::SharpFifth);
        take(Tone::PerfectFifth);
        let sixth = !seventh && third && take(Tone::Thirteenth);

        let triad = if diminished {
            "dim"
        } else if augmented {
            "aug"
        } else if minor {
            "m"
        } else {
            ""
        };
        let seventh = if diminished_seventh {
            "7"
        } else if major_seventh {
            if minor { "M7" } else { "maj7" }
        } else if minor_seventh {
            "7"
        } else if sixth {
            "6"
        } else {
            ""
        };
        let addition = if seventh.is_empty() && third && take(Tone::Ninth) {
            "add9"
        } else if seventh.is_empty() && third && take(Tone::Eleventh) {
            "add11"
        } else {
            ""
        };

        let mut parenthesized: Vec<&'static str> = rest
            .iter()
            .filter_map(|tone| match tone {
                Tone::FlatFifth => Some("b5"),
                Tone::SharpFifth => Some("#5"),
                Tone::FlatNinth => Some("b9"),
                Tone::Ninth => Some("9"),
                Tone::SharpNinth => Some("#9"),
                Tone::Eleventh => Some("11"),
                Tone::SharpEleventh => Some("#11"),
                Tone::FlatThirteenth => Some("b13"),
                Tone::Thirteenth => Some("13"),
                _ => None,
            })
            .collect();
        parenthesized.sort_by_key(|text| TENSION_ORDER.iter().position(|order| order == text));
        let fifth = has(Tone::PerfectFifth) || has(Tone::FlatFifth) || has(Tone::SharpFifth);
        if !third && suspension.is_empty() {
            parenthesized.push("omit3");
        }
        if !fifth {
            parenthesized.push("omit5");
        }

        Self {
            triad,
            seventh,
            suspension,
            addition,
            parenthesized,
        }
    }

    fn render(&self) -> String {
        let mut text = format!(
            "{}{}{}{}",
            self.triad, self.seventh, self.suspension, self.addition
        );
        if !self.parenthesized.is_empty() {
            text.push('(');
            text.push_str(&self.parenthesized.join(","));
            text.push(')');
        }
        text
    }
}

/// The order tensions and alterations are listed in, lowest degree first.
const TENSION_ORDER: [&str; 9] = ["b5", "#5", "b9", "9", "#9", "11", "#11", "b13", "13"];

#[cfg(test)]
mod tests {
    use super::*;

    fn name(root: &str, tones: &[&str]) -> Option<String> {
        quality(
            MusicalNoteName::new(root).unwrap(),
            &tones
                .iter()
                .map(|tone| MusicalNoteName::new(tone).unwrap())
                .collect::<Vec<_>>(),
        )
    }

    #[test]
    fn names_triads_sevenths_and_suspensions_in_conventional_notation() {
        for (tones, expected) in [
            (&["C", "E", "G"][..], ""),
            (&["C", "Eb", "G"], "m"),
            (&["C", "Eb", "Gb"], "dim"),
            (&["C", "E", "G#"], "aug"),
            (&["C", "E", "G", "Bb"], "7"),
            (&["C", "E", "G", "B"], "maj7"),
            (&["C", "Eb", "G", "Bb"], "m7"),
            (&["C", "Eb", "G", "B"], "mM7"),
            (&["C", "Eb", "Gb", "Bb"], "m7(b5)"),
            (&["C", "Eb", "Gb", "Bbb"], "dim7"),
            (&["C", "E", "G#", "Bb"], "aug7"),
            (&["C", "F", "G"], "sus4"),
            (&["C", "F", "G", "Bb"], "7sus4"),
            (&["C", "D", "G"], "sus2"),
            (&["C", "G"], "5"),
            (&["C", "E", "G", "A"], "6"),
            (&["C", "Eb", "G", "A"], "m6"),
        ] {
            assert_eq!(name("C", tones).as_deref(), Some(expected), "{tones:?}");
        }
    }

    #[test]
    fn lists_tensions_alterations_and_omissions_in_parentheses() {
        for (tones, expected) in [
            (&["C", "E", "G", "D"][..], "add9"),
            (&["C", "Eb", "G", "D"], "madd9"),
            (&["C", "E", "G", "A", "D"], "6(9)"),
            (&["C", "E", "G", "Bb", "D"], "7(9)"),
            (&["C", "E", "G", "Bb", "Db", "F#"], "7(b9,#11)"),
            (&["C", "E", "G", "Bb", "D#", "Ab"], "7(#9,b13)"),
            (&["C", "E", "Gb", "Bb"], "7(b5)"),
            (&["C", "E", "Bb"], "7(omit5)"),
            (&["C", "Eb", "G", "Bb", "D", "F"], "m7(9,11)"),
        ] {
            assert_eq!(name("C", tones).as_deref(), Some(expected), "{tones:?}");
        }
    }

    #[test]
    fn reads_intervals_from_spelling_across_the_octave_and_rejects_unnamed_ones() {
        // B major seventh flat nine wraps past C: the ninth is spelled C.
        assert_eq!(
            name("B", &["B", "D#", "F#", "A", "C"]).as_deref(),
            Some("7(b9)")
        );
        // A doubly augmented second has no name in this notation.
        assert_eq!(name("C", &["C", "D##", "G"]), None);
    }
}
