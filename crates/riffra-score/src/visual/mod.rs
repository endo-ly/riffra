//! Deterministic, time-expanded data for drawing a Project.
//!
//! Every instant is a second from the start of the song, so consumers never
//! read the tempo map, the Score, or the canonical arrangement themselves.

mod category;
mod chord_name;
mod drums;
mod harmony;

use crate::score::syntax;
use crate::score_yaml::locate::LinkedScore;
pub use category::TrackCategory;
pub use harmony::{ChordRole, VisualChord};
use riffra_core::{
    CreativeSession, InstrumentControlEventKind, MidiClip, MidiEventKind, MusicalFraction,
    MusicalNoteName, MusicalPosition, ProjectTimebase, TimelineTick, Track, TrackId, TrackKind,
    WorkState, entire_arrangement_end_tick,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use ts_rs::TS;

/// The version of the snapshot contract.
const SCHEMA_VERSION: u32 = 1;

/// The file an export writes the snapshot to.
const SNAPSHOT_FILE: &str = "visual.json";

/// The prefix of the hidden staging directory an export writes into before publishing.
const STAGING_PREFIX: &str = ".riffra-visual-export-";

/// The Showcase renderer bundle an export requires among the shipped resources.
const RENDERER_FILE: &str = "visual-renderer.js";

/// Result of exporting a visual snapshot and its renderer.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct VisualExport {
    /// Folder the visual export was written to.
    pub path: String,
}

/// Writes the active Project's visual snapshot and the renderer that draws it.
#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ProjectExportVisualParams {
    /// Folder to create; it must not exist.
    pub path: PathBuf,
}

/// Writes the active Project's visual snapshot and the Showcase renderer into a new folder.
///
/// # Errors
///
/// Returns an error when the folder exists, when the Project has no clip to
/// measure, when the Showcase resources are missing, or when a file cannot be
/// written.
pub fn export(
    session: &CreativeSession,
    work: &WorkState,
    showcase_resources_root: &Path,
    params: &ProjectExportVisualParams,
) -> Result<VisualExport, String> {
    if params.path.exists() {
        return Err(format!(
            "visual export folder already exists: {}",
            params.path.display()
        ));
    }
    let snapshot = snapshot_optional(session, work)
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "visual export requires a positive-duration clip".to_owned())?;
    if !showcase_resources_root.join(RENDERER_FILE).is_file() {
        return Err(format!(
            "showcase resources are missing: {}",
            showcase_resources_root.display()
        ));
    }
    match write_export(&snapshot, showcase_resources_root, &params.path) {
        Ok(()) => {}
        Err(WriteExportError::DestinationExists) => {
            return Err(format!(
                "visual export folder already exists: {}",
                params.path.display()
            ));
        }
        Err(WriteExportError::Io(error)) => {
            return Err(format!("could not write visual export: {error}"));
        }
    }
    Ok(VisualExport {
        path: params.path.to_string_lossy().into_owned(),
    })
}

enum WriteExportError {
    DestinationExists,
    Io(std::io::Error),
}

impl From<std::io::Error> for WriteExportError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

fn write_export(
    snapshot: &VisualSnapshot,
    showcase_resources_root: &Path,
    folder: &Path,
) -> Result<(), WriteExportError> {
    let destination = folder.components().collect::<PathBuf>();
    let parent = match destination.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    std::fs::create_dir_all(parent)?;
    let staging = StagingExport::create(parent)?;
    std::fs::write(
        staging.path.join(SNAPSHOT_FILE),
        serde_json::to_vec_pretty(snapshot).map_err(std::io::Error::other)?,
    )?;
    for entry in std::fs::read_dir(showcase_resources_root)? {
        let entry = entry?;
        if entry.file_type()?.is_file() {
            std::fs::copy(entry.path(), staging.path.join(entry.file_name()))?;
        }
    }
    staging.publish(&destination).map_err(|error| {
        if error.kind() == std::io::ErrorKind::AlreadyExists {
            WriteExportError::DestinationExists
        } else {
            WriteExportError::Io(error)
        }
    })?;
    Ok(())
}

/// A hidden directory an export fills before renaming it into place.
struct StagingExport {
    path: PathBuf,
    published: bool,
}

impl StagingExport {
    fn create(parent: &Path) -> std::io::Result<Self> {
        loop {
            let path = parent.join(format!("{STAGING_PREFIX}{}.tmp", uuid::Uuid::now_v7()));
            match std::fs::create_dir(&path) {
                Ok(()) => {
                    return Ok(Self {
                        path,
                        published: false,
                    });
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        }
    }

    fn publish(mut self, destination: &Path) -> std::io::Result<()> {
        riffra_host::rename_without_replace(&self.path, destination)?;
        self.published = true;
        Ok(())
    }
}

impl Drop for StagingExport {
    fn drop(&mut self) {
        if !self.published
            && let Err(error) = std::fs::remove_dir_all(&self.path)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            tracing::error!(
                %error,
                path = %self.path.display(),
                "visual export staging directory cleanup failed"
            );
        }
    }
}

/// Builds the visual snapshot of the active Project.
///
/// Returns `None` when the Project has no clip to measure.
///
/// # Errors
/// Returns an error when the linked Score cannot be read or a time cannot be
/// converted.
pub fn snapshot_optional(
    session: &CreativeSession,
    work: &WorkState,
) -> Result<Option<VisualSnapshot>, String> {
    let end_tick = entire_arrangement_end_tick(session);
    if end_tick == 0 {
        return Ok(None);
    }
    let timebase = &session.arrangement.timebase;
    let linked = LinkedScore::load(session).map_err(|error| error.to_string())?;
    let sections = sections(session, linked.as_deref(), timebase);
    let chords = harmony::chords(session, &sections, timebase);
    let mut tracks = tracks(session, work, end_tick, timebase, linked.as_deref());
    for track in &mut tracks {
        if track.category != TrackCategory::Drums {
            for note in &mut track.notes {
                note.chord_role = harmony::chord_role(note.midi, note.start_tick, &chords);
            }
        }
        harmony::mark_top(&mut track.notes);
    }
    let drum_lanes = drums::lanes(&tracks, linked.as_deref(), timebase)?;
    Ok(Some(VisualSnapshot {
        schema_version: SCHEMA_VERSION,
        title: session.project_name.clone().unwrap_or_default(),
        duration_sec: timebase.ticks_to_seconds(end_tick),
        tempos: timebase
            .tempo_changes
            .iter()
            .map(|change| VisualTempo {
                t: timebase.ticks_to_seconds(change.tick),
                bpm: change.bpm,
            })
            .collect(),
        meters: timebase
            .time_signature_changes
            .iter()
            .map(|change| {
                Ok(VisualMeter {
                    t: timebase.ticks_to_seconds(change.tick),
                    bar: timebase
                        .tick_to_musical_position(TimelineTick(change.tick))
                        .map_err(|error| error.to_string())?
                        .bar,
                    numerator: change.numerator,
                    denominator: change.denominator,
                })
            })
            .collect::<Result<Vec<_>, String>>()?,
        beats: beats(timebase, end_tick),
        sections,
        chords,
        tracks: tracks
            .into_iter()
            .map(|track| track.into_visual(timebase))
            .collect(),
        drum_lanes,
    }))
}

/// A time-expanded view of the active Project that a renderer draws.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct VisualSnapshot {
    pub schema_version: u32,
    pub title: String,
    pub duration_sec: f64,
    pub tempos: Vec<VisualTempo>,
    pub meters: Vec<VisualMeter>,
    pub beats: Vec<VisualBeat>,
    pub sections: Vec<VisualSection>,
    pub chords: Vec<VisualChord>,
    pub tracks: Vec<VisualTrack>,
    pub drum_lanes: Vec<VisualDrumLane>,
}

/// A tempo change and its time from the start of the song.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct VisualTempo {
    pub t: f64,
    pub bpm: f64,
}

/// A time-signature change and the bar it starts.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct VisualMeter {
    pub t: f64,
    pub bar: u32,
    pub numerator: u8,
    pub denominator: u8,
}

/// One beat of the arrangement.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct VisualBeat {
    pub t: f64,
    pub bar: u32,
    pub beat: u32,
    pub downbeat: bool,
}

/// One region of the arrangement and its key.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct VisualSection {
    pub name: String,
    pub occurrence: u32,
    pub start_sec: f64,
    pub end_sec: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub key: Option<VisualKey>,
    #[serde(skip)]
    #[ts(skip)]
    pub(crate) start_tick: u64,
    #[serde(skip)]
    #[ts(skip)]
    pub(crate) end_tick: u64,
}

/// The key one section is written in, resolved to pitch classes.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct VisualKey {
    pub tonic: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub scale: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub tonic_pc: Option<u8>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scale_pcs: Vec<u8>,
}

/// One playable Track with its notes and sustain ranges.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct VisualTrack {
    pub id: TrackId,
    pub name: String,
    pub category: TrackCategory,
    pub notes: Vec<VisualNote>,
    pub sustain: Vec<VisualSustain>,
}

/// A sustain pedal range.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct VisualSustain {
    pub start_sec: f64,
    pub end_sec: f64,
}

/// One sounding note.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct VisualNote {
    pub start_sec: f64,
    pub end_sec: f64,
    pub midi: u8,
    pub velocity: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub chord_role: Option<ChordRole>,
    pub top: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub lyric: Option<String>,
    #[serde(skip)]
    #[ts(skip)]
    pub(crate) id: String,
    #[serde(skip)]
    #[ts(skip)]
    pub(crate) start_tick: u64,
    #[serde(skip)]
    #[ts(skip)]
    pub(crate) end_tick: u64,
    #[serde(skip)]
    #[ts(skip)]
    pub(crate) channel: u8,
    #[serde(skip)]
    #[ts(skip)]
    pub(crate) source_midi: u8,
}

/// One drum pitch of a Track.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct VisualDrumLane {
    pub track_id: TrackId,
    pub pitch: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub label: Option<String>,
    pub hits: Vec<VisualDrumHit>,
}

/// One drum hit on a lane.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct VisualDrumHit {
    pub t: f64,
    pub bar: u32,
    pub step: u64,
    pub velocity: u8,
    pub accent: bool,
}

/// One Instrument Track's playable notes before their visual meaning is set.
struct TrackVisual<'a> {
    track: &'a Track,
    category: TrackCategory,
    notes: Vec<VisualNote>,
    /// Merged sustain pedal ranges in ticks.
    sustain: Vec<(u64, u64)>,
}

impl TrackVisual<'_> {
    fn into_visual(self, timebase: &ProjectTimebase) -> VisualTrack {
        VisualTrack {
            id: self.track.id.clone(),
            name: self.track.name.clone(),
            category: self.category,
            notes: self.notes,
            sustain: self
                .sustain
                .into_iter()
                .map(|(start, end)| VisualSustain {
                    start_sec: timebase.ticks_to_seconds(start),
                    end_sec: timebase.ticks_to_seconds(end),
                })
                .collect(),
        }
    }
}

fn beats(timebase: &ProjectTimebase, end_tick: u64) -> Vec<VisualBeat> {
    let mut beats = Vec::new();
    let mut bar = 1_u32;
    while let Ok(TimelineTick(bar_start)) = timebase.musical_position_to_tick(MusicalPosition {
        bar,
        beat: 1,
        offset: MusicalFraction::default(),
    }) {
        if bar_start >= end_tick {
            break;
        }
        let numerator = timebase
            .time_signature_changes
            .iter()
            .rev()
            .find(|change| change.tick <= bar_start)
            .expect("validated project timebase")
            .numerator;
        for beat in 1..=u32::from(numerator) {
            let Ok(tick) = timebase.musical_position_to_tick(MusicalPosition {
                bar,
                beat,
                offset: MusicalFraction::default(),
            }) else {
                // A meter change truncates this bar; its later beats do not exist.
                break;
            };
            beats.push(VisualBeat {
                t: timebase.ticks_to_seconds(tick.0),
                bar,
                beat,
                downbeat: beat == 1,
            });
        }
        bar += 1;
    }
    beats
}

fn sections(
    session: &CreativeSession,
    linked: Option<&LinkedScore>,
    timebase: &ProjectTimebase,
) -> Vec<VisualSection> {
    let mut occurrences = BTreeMap::new();
    let mut sections = Vec::new();
    for region in &session.arrangement.regions {
        let occurrence = occurrences.entry(region.name.clone()).or_insert(0_u32);
        *occurrence += 1;
        let key = linked
            .and_then(|score| score.occurrence(&region.name, region.start_tick.0, timebase.ppq))
            .map(visual_key);
        sections.push(VisualSection {
            name: region.name.clone(),
            occurrence: *occurrence,
            start_sec: timebase.ticks_to_seconds(region.start_tick.0),
            end_sec: timebase.ticks_to_seconds(region.end_tick.0),
            key,
            start_tick: region.start_tick.0,
            end_tick: region.end_tick.0,
        });
    }
    sections
}

/// Resolves one Score occurrence to the key its section is drawn in.
fn visual_key(occurrence: &crate::score::Occurrence) -> VisualKey {
    let tonic_pc = MusicalNoteName::new(&occurrence.tonic)
        .ok()
        .map(MusicalNoteName::pitch_class);
    let scale_pcs = occurrence
        .scale
        .as_deref()
        .zip(tonic_pc)
        .map(|(scale, tonic_pc)| pitch_classes(tonic_pc, scale_offsets(scale)))
        .unwrap_or_default();
    VisualKey {
        tonic: occurrence.tonic.clone(),
        scale: occurrence.scale.clone(),
        tonic_pc,
        scale_pcs,
    }
}

/// Returns the semitone offsets of a built-in Score scale.
fn scale_offsets(scale: &str) -> Vec<i32> {
    syntax::degrees(scale).map_or_else(Vec::new, |degrees| syntax::offsets(degrees.iter().copied()))
}

/// Places semitone offsets onto the circle of pitch classes.
fn pitch_classes(tonic_pc: u8, offsets: Vec<i32>) -> Vec<u8> {
    let mut pitch_classes = offsets
        .into_iter()
        .map(|offset| (i32::from(tonic_pc) + offset).rem_euclid(12) as u8)
        .collect::<Vec<_>>();
    pitch_classes.sort_unstable();
    pitch_classes.dedup();
    pitch_classes
}

fn tracks<'a>(
    session: &'a CreativeSession,
    work: &WorkState,
    end_tick: u64,
    timebase: &ProjectTimebase,
    linked: Option<&LinkedScore>,
) -> Vec<TrackVisual<'a>> {
    let arrangement = &session.arrangement;
    let mut tracks = Vec::new();
    for track in &arrangement.tracks {
        if track.kind != TrackKind::Instrument || work.track(&track.id).muted {
            continue;
        }
        let Some(instrument) = track.instrument.as_ref().filter(|item| !item.bypassed) else {
            continue;
        };
        let mut notes = Vec::new();
        let mut sustain = Vec::new();
        for clip in arrangement
            .midi_clips
            .iter()
            .filter(|clip| clip.track_id == track.id && !clip.muted)
        {
            for (pass_start, pass_end) in passes(clip, end_tick) {
                for note in &clip.notes {
                    let start_tick = pass_start.saturating_add(note.start_tick.0);
                    if start_tick >= end_tick {
                        continue;
                    }
                    let Some(midi) = instrument.midi.output_note(note.note) else {
                        continue;
                    };
                    if instrument
                        .midi
                        .keyswitches
                        .iter()
                        .any(|keyswitch| keyswitch.note == midi)
                    {
                        continue;
                    }
                    let note_end = start_tick.saturating_add(note.duration_ticks).min(pass_end);
                    notes.push(VisualNote {
                        start_sec: timebase.ticks_to_seconds(start_tick),
                        end_sec: timebase.ticks_to_seconds(note_end),
                        midi,
                        velocity: note.velocity,
                        chord_role: None,
                        top: false,
                        lyric: note.lyric.clone(),
                        id: note.id.clone(),
                        start_tick,
                        end_tick: note_end,
                        channel: note.channel,
                        source_midi: note.note,
                    });
                }
                sustain.extend(sustain_ranges(clip, pass_start, pass_end));
            }
        }
        if notes.is_empty() {
            continue;
        }
        notes.sort_by(|left, right| {
            (left.start_tick, left.midi, &left.id).cmp(&(right.start_tick, right.midi, &right.id))
        });
        tracks.push(TrackVisual {
            track,
            category: category::classify(track, &notes, timebase.ppq, linked),
            notes,
            sustain: merge_ranges(sustain),
        });
    }
    tracks
}

/// Returns the tick range of every pass a Clip plays on the arrangement.
fn passes(clip: &MidiClip, end_tick: u64) -> Vec<(u64, u64)> {
    let mut passes = Vec::new();
    let mut start = clip.start_tick.0;
    while start < end_tick {
        passes.push((
            start,
            start.saturating_add(clip.duration_ticks).min(end_tick),
        ));
        if !clip.loop_enabled {
            break;
        }
        start = start.saturating_add(clip.duration_ticks);
    }
    passes
}

fn sustain_ranges(clip: &MidiClip, pass_start: u64, pass_end: u64) -> Vec<(u64, u64)> {
    let mut events = Vec::new();
    for event in &clip.instrument_control_events {
        if let InstrumentControlEventKind::SustainPedal { down } = event.kind {
            events.push((event.tick.0, down));
        }
    }
    for event in &clip.events {
        if event.kind == MidiEventKind::ControlChange && event.data1 == 64 {
            events.push((event.tick.0, event.data2 >= 64));
        }
    }
    // A release precedes a press at the same tick.
    events.sort_by_key(|event| (event.0, event.1));
    let mut ranges = Vec::new();
    let mut pressed = None;
    for (tick, down) in events {
        match (down, pressed) {
            (true, None) => pressed = Some(tick),
            (false, Some(from)) => {
                ranges.push((
                    pass_start.saturating_add(from),
                    pass_start.saturating_add(tick),
                ));
                pressed = None;
            }
            _ => {}
        }
    }
    if let Some(from) = pressed {
        ranges.push((pass_start + from, pass_end));
    }
    ranges
        .into_iter()
        .filter(|(start, end)| start < end)
        .collect()
}

/// Merges overlapping and touching ranges into one ordered list.
fn merge_ranges(mut ranges: Vec<(u64, u64)>) -> Vec<(u64, u64)> {
    ranges.sort_unstable();
    let mut merged: Vec<(u64, u64)> = Vec::new();
    for (start, end) in ranges {
        match merged.last_mut() {
            Some(last) if start <= last.1 => last.1 = last.1.max(end),
            _ => merged.push((start, end)),
        }
    }
    merged
}

#[cfg(test)]
mod tests {
    use super::*;
    use riffra_core::{
        InstrumentControlEvent, InstrumentKeyswitch, InstrumentMidiSettings, MidiEvent, MidiNote,
        ScoreSource, TempoChange, TimeSignatureChange, TimelineRegion, TrackInstrument,
    };

    fn instrument(
        transpose_semitones: i16,
        keyswitches: Vec<InstrumentKeyswitch>,
    ) -> TrackInstrument {
        let mut instrument = TrackInstrument::built_in(
            "device:instrument".try_into().unwrap(),
            "Keys".into(),
            "01-keys".into(),
            "{}".into(),
        )
        .unwrap();
        instrument.midi = InstrumentMidiSettings {
            transpose_semitones,
            playable_notes: None,
            keyswitches,
        };
        instrument
    }

    fn track(id: &str, instrument: TrackInstrument) -> Track {
        let mut track = Track::instrument(id.try_into().unwrap(), id.into());
        track.instrument = Some(instrument);
        track
    }

    fn clip(id: &str, track_id: &str, start_tick: u64, duration_ticks: u64) -> MidiClip {
        MidiClip {
            id: id.try_into().unwrap(),
            name: id.into(),
            track_id: track_id.try_into().unwrap(),
            asset_id: None,
            start_tick: TimelineTick(start_tick),
            duration_ticks,
            notes: Vec::new(),
            events: Vec::new(),
            instrument_control_events: Vec::new(),
            muted: false,
            loop_enabled: false,
            recording_take_id: None,
        }
    }

    fn note(id: &str, note: u8, start_tick: u64, duration_ticks: u64) -> MidiNote {
        MidiNote {
            lyric: None,
            id: id.into(),
            note,
            start_tick: TimelineTick(start_tick),
            duration_ticks,
            velocity: 100,
            channel: 1,
        }
    }

    fn pedal(id: &str, tick: u64, down: bool) -> InstrumentControlEvent {
        InstrumentControlEvent {
            id: id.into(),
            tick: TimelineTick(tick),
            source_order: 0,
            kind: InstrumentControlEventKind::SustainPedal { down },
        }
    }

    fn controller(id: &str, tick: u64, value: u8) -> MidiEvent {
        MidiEvent {
            id: id.into(),
            kind: MidiEventKind::ControlChange,
            tick: TimelineTick(tick),
            channel: 1,
            data1: 64,
            data2: value,
        }
    }

    #[test]
    fn beats_and_notes_convert_through_tempo_and_meter_changes() {
        // Arrange
        let mut session = CreativeSession::new(0);
        session.arrangement.timebase.tempo_changes = vec![
            TempoChange {
                tick: 0,
                bpm: 120.0,
            },
            TempoChange {
                tick: 1920,
                bpm: 60.0,
            },
        ];
        session.arrangement.timebase.time_signature_changes = vec![
            TimeSignatureChange {
                tick: 0,
                numerator: 4,
                denominator: 4,
            },
            TimeSignatureChange {
                tick: 3840,
                numerator: 3,
                denominator: 4,
            },
        ];
        session.arrangement.tracks = vec![track("keys", instrument(0, Vec::new()))];
        let mut clip = clip("clip", "keys", 0, 6720);
        clip.notes = vec![note("held", 60, 2880, 960)];
        session.arrangement.midi_clips = vec![clip];

        // Act
        let snapshot = snapshot_optional(&session, &WorkState::for_song(&session))
            .unwrap()
            .unwrap();

        // Assert
        assert_eq!(
            snapshot
                .tempos
                .iter()
                .map(|tempo| (tempo.t, tempo.bpm))
                .collect::<Vec<_>>(),
            [(0.0, 120.0), (1.0, 60.0)]
        );
        assert_eq!(
            snapshot
                .meters
                .iter()
                .map(|meter| (meter.t, meter.bar, meter.numerator, meter.denominator))
                .collect::<Vec<_>>(),
            [(0.0, 1, 4, 4), (3.0, 2, 3, 4)]
        );
        assert_eq!(
            snapshot
                .beats
                .iter()
                .map(|beat| (beat.t, beat.bar, beat.beat, beat.downbeat))
                .collect::<Vec<_>>(),
            [
                (0.0, 1, 1, true),
                (0.5, 1, 2, false),
                (1.0, 1, 3, false),
                (2.0, 1, 4, false),
                (3.0, 2, 1, true),
                (4.0, 2, 2, false),
                (5.0, 2, 3, false),
            ]
        );
        assert_eq!(snapshot.duration_sec, 6.0);
        assert_eq!(
            snapshot.tracks[0]
                .notes
                .iter()
                .map(|note| (note.start_sec, note.end_sec))
                .collect::<Vec<_>>(),
            [(2.0, 3.0)]
        );
    }

    const KEYED: &str = r#"{
        "meta":{"title":"Keyed","bpm":120,"meter":"4/4","tuning":"12edo","gate":1},
        "form":[
            {"section":"first","bars":1,"tonic":"F","scale":"ionian"},
            {"section":"second","bars":1,"tonic":"A","scale":"harmonic_minor"}
        ],
        "sections":{"first":{},"second":{}},
        "instruments":{"lead":{"preset":"TEST/001-lead"}}
    }"#;

    #[test]
    fn linked_score_sections_carry_their_key_and_unlinked_projects_do_not() {
        // Arrange
        let mut session = CreativeSession::new(0);
        session.settings.mixdown.musical_end_tick = 9600;
        session.arrangement.regions = vec![
            TimelineRegion {
                id: "region:1".into(),
                name: "first".into(),
                start_tick: TimelineTick(0),
                end_tick: TimelineTick(3840),
            },
            TimelineRegion {
                id: "region:2".into(),
                name: "second".into(),
                start_tick: TimelineTick(3840),
                end_tick: TimelineTick(7680),
            },
            TimelineRegion {
                id: "region:3".into(),
                name: "first".into(),
                start_tick: TimelineTick(7680),
                end_tick: TimelineTick(9600),
            },
        ];
        session.score_source = Some(ScoreSource {
            file_name: "score.yaml".into(),
            yaml: KEYED.into(),
            path: None,
            bindings: Default::default(),
            production_inputs: Default::default(),
        });

        // Act
        let linked = snapshot_optional(&session, &WorkState::for_song(&session))
            .unwrap()
            .unwrap();
        session.score_source = None;
        let unlinked = snapshot_optional(&session, &WorkState::for_song(&session))
            .unwrap()
            .unwrap();

        // Assert
        assert_eq!(
            linked
                .sections
                .iter()
                .map(|section| (
                    section.occurrence,
                    section.key.as_ref().map(|key| (
                        key.tonic.as_str(),
                        key.scale.as_deref(),
                        key.tonic_pc,
                        key.scale_pcs.clone()
                    ))
                ))
                .collect::<Vec<_>>(),
            [
                (
                    1,
                    Some(("F", Some("ionian"), Some(5), vec![0, 2, 4, 5, 7, 9, 10]))
                ),
                (
                    1,
                    Some((
                        "A",
                        Some("harmonic_minor"),
                        Some(9),
                        vec![0, 2, 4, 5, 8, 9, 11]
                    ))
                ),
                (2, None),
            ]
        );
        assert_eq!(
            serde_json::to_value(linked.sections[0].key.as_ref().unwrap()).unwrap(),
            serde_json::json!({
                "tonic": "F",
                "scale": "ionian",
                "tonicPc": 5,
                "scalePcs": [0, 2, 4, 5, 7, 9, 10],
            })
        );
        assert!(
            unlinked
                .sections
                .iter()
                .all(|section| section.key.is_none())
        );
    }

    fn keyed_sections(yaml: &str) -> Vec<VisualSection> {
        let mut session = CreativeSession::new(0);
        session.settings.mixdown.musical_end_tick = 3840;
        session.arrangement.regions = vec![TimelineRegion {
            id: "region:1".into(),
            name: "first".into(),
            start_tick: TimelineTick(0),
            end_tick: TimelineTick(3840),
        }];
        session.score_source = Some(ScoreSource {
            file_name: "score.yaml".into(),
            yaml: yaml.into(),
            path: None,
            bindings: Default::default(),
            production_inputs: Default::default(),
        });
        snapshot_optional(&session, &WorkState::for_song(&session))
            .unwrap()
            .unwrap()
            .sections
    }

    #[test]
    fn builtin_scales_resolve_through_their_degree_definitions() {
        // Arrange
        let custom = r#"{
            "meta":{"title":"Custom","bpm":120,"meter":"4/4","tuning":"12edo","gate":1},
            "form":[{"section":"first","bars":1,"tonic":"D","scale":"aeolian"}],
            "sections":{"first":{}},
            "instruments":{"lead":{"preset":"TEST/001-lead"}}
        }"#;
        let unspecified = r#"{
            "meta":{"title":"Unspecified","bpm":120,"meter":"4/4","tuning":"12edo","gate":1},
            "form":[{"section":"first","bars":1,"tonic":"D"}],
            "sections":{"first":{}},
            "instruments":{"lead":{"preset":"TEST/001-lead"}}
        }"#;

        // Act
        let custom = keyed_sections(custom);
        let unspecified = keyed_sections(unspecified);

        // Assert
        assert_eq!(
            custom[0].key.as_ref().map(|key| (
                key.scale.as_deref(),
                key.tonic_pc,
                key.scale_pcs.as_slice()
            )),
            Some((Some("aeolian"), Some(2), &[0, 2, 4, 5, 7, 9, 10][..]))
        );
        assert_eq!(
            unspecified[0].key.as_ref().map(|key| (
                key.scale.as_deref(),
                key.tonic_pc,
                key.scale_pcs.len()
            )),
            Some((None, Some(2), 0))
        );
        assert_eq!(
            serde_json::to_value(unspecified[0].key.as_ref().unwrap()).unwrap(),
            serde_json::json!({"tonic": "D", "tonicPc": 2})
        );
    }

    #[test]
    fn notes_reflect_mute_bypass_keyswitches_transposition_and_loops() {
        // Arrange
        let mut session = CreativeSession::new(0);
        session.settings.mixdown.musical_end_tick = 2520;
        let muted = track("muted", instrument(0, Vec::new()));
        let mut bypassed = track("bypassed", instrument(0, Vec::new()));
        bypassed.instrument.as_mut().unwrap().bypassed = true;
        session.arrangement.tracks = vec![
            track(
                "keys",
                instrument(
                    12,
                    vec![InstrumentKeyswitch {
                        note: 24,
                        name: "Soft".into(),
                    }],
                ),
            ),
            muted,
            bypassed,
            Track::audio("audio".try_into().unwrap(), "Audio".into()),
        ];
        let mut looping = clip("clip:loop", "keys", 0, 960);
        looping.loop_enabled = true;
        looping.notes = vec![
            note("held", 60, 480, 480),
            note("keyswitch", 12, 0, 480),
            note("unmapped", 120, 0, 480),
        ];
        let mut silent = clip("clip:muted", "muted", 0, 960);
        silent.muted = true;
        silent.notes = vec![note("silent", 60, 0, 480)];
        let mut bypassed_clip = clip("clip:bypassed", "bypassed", 0, 960);
        bypassed_clip.notes = vec![note("bypassed", 60, 0, 480)];
        session.arrangement.midi_clips = vec![looping, silent, bypassed_clip];

        let mut work = WorkState::for_song(&session);
        work.track_mut(&"muted".try_into().unwrap()).muted = true;

        // Act
        let snapshot = snapshot_optional(&session, &work).unwrap().unwrap();

        // Assert
        assert_eq!(
            snapshot
                .tracks
                .iter()
                .map(|track| (track.name.as_str(), track.notes.len()))
                .collect::<Vec<_>>(),
            [("keys", 3)]
        );
        assert_eq!(
            snapshot.tracks[0]
                .notes
                .iter()
                .map(|note| (note.start_sec, note.end_sec, note.midi))
                .collect::<Vec<_>>(),
            [(0.25, 0.5, 72), (0.75, 1.0, 72), (1.25, 1.3125, 72)]
        );
    }

    #[test]
    fn sustain_ranges_merge_pedal_and_controller_events() {
        // Arrange
        let mut session = CreativeSession::new(0);
        session.arrangement.tracks = vec![track("keys", instrument(0, Vec::new()))];
        let mut first = clip("clip:first", "keys", 0, 1920);
        first.notes = vec![note("held", 60, 0, 1920)];
        first.instrument_control_events = vec![
            pedal("late", 1500, true),
            pedal("release", 480, false),
            pedal("press", 0, true),
        ];
        first.events = vec![controller("down", 960, 100), controller("up", 1200, 0)];
        let mut second = clip("clip:second", "keys", 1920, 960);
        second.notes = vec![note("tail", 60, 0, 480)];
        second.instrument_control_events = vec![pedal("next", 0, true), pedal("off", 480, false)];
        session.arrangement.midi_clips = vec![first, second];

        // Act
        let snapshot = snapshot_optional(&session, &WorkState::for_song(&session))
            .unwrap()
            .unwrap();

        // Assert
        assert_eq!(
            snapshot.tracks[0]
                .sustain
                .iter()
                .map(|sustain| (sustain.start_sec, sustain.end_sec))
                .collect::<Vec<_>>(),
            [(0.0, 0.25), (0.5, 0.625), (0.78125, 1.25)]
        );
    }

    fn temp_dir(label: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "riffra-visual-{label}-{}",
            riffra_host::new_instance_id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn session_with_a_clip() -> CreativeSession {
        let mut session = CreativeSession::new(0);
        session.arrangement.tracks = vec![track("keys", instrument(0, Vec::new()))];
        let mut clip = clip("clip", "keys", 0, 1920);
        clip.notes = vec![note("n", 60, 0, 480)];
        session.arrangement.midi_clips = vec![clip];
        session
    }

    fn export_params(path: &Path) -> ProjectExportVisualParams {
        ProjectExportVisualParams {
            path: path.to_path_buf(),
        }
    }

    #[test]
    fn export_writes_the_snapshot_and_copies_the_showcase_resources() {
        // Arrange
        let root = temp_dir("export");
        let resources = root.join("showcase");
        std::fs::create_dir(&resources).unwrap();
        std::fs::write(resources.join("visual-renderer.js"), b"export {};").unwrap();
        std::fs::write(resources.join("OFL-Inter.txt"), b"license").unwrap();
        let session = session_with_a_clip();
        let folder = root.join("out");

        // Act
        let result = export(
            &session,
            &WorkState::for_song(&session),
            &resources,
            &export_params(&folder),
        )
        .unwrap();

        // Assert
        assert_eq!(result.path, folder.to_string_lossy());
        assert_eq!(
            std::fs::read(folder.join("visual.json")).unwrap(),
            serde_json::to_vec_pretty(
                &snapshot_optional(&session, &WorkState::for_song(&session))
                    .unwrap()
                    .unwrap()
            )
            .unwrap()
        );
        assert_eq!(
            std::fs::read(folder.join("visual-renderer.js")).unwrap(),
            b"export {};"
        );
        assert_eq!(
            std::fs::read(folder.join("OFL-Inter.txt")).unwrap(),
            b"license"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn staging_publish_failure_keeps_the_destination_and_removes_the_staging_directory() {
        // Arrange
        let root = temp_dir("export-publish");
        let destination = root.join("out");
        std::fs::write(&destination, b"occupied").unwrap();
        let staging = StagingExport::create(&root).unwrap();
        let staging_path = staging.path.clone();
        std::fs::write(staging_path.join(SNAPSHOT_FILE), b"staged").unwrap();

        // Act
        let result = staging.publish(&destination);

        // Assert
        assert!(result.is_err());
        assert_eq!(std::fs::read(&destination).unwrap(), b"occupied");
        assert!(!staging_path.exists());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn export_rejects_before_writing_anything() {
        // Arrange
        let root = temp_dir("export-rejected");
        let resources = root.join("showcase");
        std::fs::create_dir(&resources).unwrap();
        std::fs::write(resources.join("visual-renderer.js"), b"export {};").unwrap();
        let existing = root.join("existing");
        std::fs::create_dir(&existing).unwrap();
        let missing_resources = root.join("no-resources");
        let empty_folder = root.join("empty-out");
        let incomplete_folder = root.join("incomplete-out");
        let session = session_with_a_clip();

        // Act
        let work = WorkState::for_song(&session);
        let empty = CreativeSession::new(0);
        let on_existing = export(&session, &work, &resources, &export_params(&existing));
        let on_empty_project = export(
            &empty,
            &WorkState::for_song(&empty),
            &resources,
            &export_params(&empty_folder),
        );
        let without_resources = export(
            &session,
            &work,
            &missing_resources,
            &export_params(&incomplete_folder),
        );

        // Assert
        assert_eq!(
            on_existing.unwrap_err(),
            format!(
                "visual export folder already exists: {}",
                existing.display()
            )
        );
        assert_eq!(
            on_empty_project.unwrap_err(),
            "visual export requires a positive-duration clip"
        );
        assert_eq!(
            without_resources.unwrap_err(),
            format!(
                "showcase resources are missing: {}",
                missing_resources.display()
            )
        );
        assert!(!empty_folder.exists());
        assert!(!incomplete_folder.exists());
        assert_eq!(std::fs::read_dir(&existing).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(root);
    }
}
