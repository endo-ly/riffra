import { midiToLabel } from './format';
import type {
  VisualNote,
  VisualSnapshot,
  VisualSection,
  VisualTempo,
  VisualTrack,
} from './generated';

/** One deterministic attack lane of the rhythm view. */
export interface PulseLane {
  name: string;
  hits: PulseHit[];
}

export interface PulseHit {
  t: number;
  accent: boolean;
}

/** Categories in the order non-drum pulse lanes are chosen. */
const PULSE_PRIORITY = ['bass', 'chords', 'arp', 'lead', 'vocal'] as const;
/** Velocity at which an attack counts as an accent. */
const ACCENT_VELOCITY = 110;
/** Maximum number of non-drum pulse lanes. */
const MAX_PULSE_LANES = 4;

function lastIndexAtOrBefore<T>(
  items: readonly T[],
  start: (item: T) => number,
  timeSec: number,
): number {
  let low = 0;
  let high = items.length - 1;
  let found = -1;
  while (low <= high) {
    const middle = Math.floor((low + high) / 2);
    const item = items[middle];
    if (item !== undefined && start(item) <= timeSec) {
      found = middle;
      low = middle + 1;
    } else {
      high = middle - 1;
    }
  }
  return found;
}

/** Returns the index of the first sorted item whose timestamp from `timeOf` is at or after `targetSec`. */
export function findFirstAtOrAfterBy<T>(
  items: readonly T[],
  timeOf: (item: T) => number,
  targetSec: number,
): number {
  let low = 0;
  let high = items.length;
  while (low < high) {
    const mid = Math.floor((low + high) / 2);
    const item = items[mid];
    if (item !== undefined && timeOf(item) < targetSec) {
      low = mid + 1;
    } else {
      high = mid;
    }
  }
  return low;
}

/** Returns the index of the first time-ordered item, such as a beat, at or after `targetSec`. */
export function findFirstAtOrAfter(
  items: readonly { readonly t: number }[],
  targetSec: number,
): number {
  return findFirstAtOrAfterBy(items, (item) => item.t, targetSec);
}

/** Returns the tempo in effect at `timeSec`. */
export function findTempoAt(snapshot: VisualSnapshot, timeSec: number): VisualTempo | null {
  const index = lastIndexAtOrBefore(snapshot.tempos, (tempo) => tempo.t, timeSec);
  return snapshot.tempos[index] ?? null;
}

/** Returns the section sounding at `timeSec`. */
export function findSectionAt(snapshot: VisualSnapshot, timeSec: number): VisualSection | null {
  const index = lastIndexAtOrBefore(snapshot.sections, (section) => section.startSec, timeSec);
  return snapshot.sections[index] ?? null;
}

/**
 * Returns the index of the last chord that started at or before `timeSec`, or
 * `-1` before the first chord. The chord may already have ended.
 */
export function findChordIndexAt(snapshot: VisualSnapshot, timeSec: number): number {
  return lastIndexAtOrBefore(snapshot.chords, (chord) => chord.startSec, timeSec);
}

/**
 * Builds the rhythm lanes drawn for a snapshot.
 *
 * Drum Tracks keep one lane per output pitch. Other Tracks contribute attack
 * lanes derived from their surviving notes and sustain ranges.
 */
export function derivePulseLanes(snapshot: VisualSnapshot): PulseLane[] {
  if (snapshot.drumLanes.length > 0) return drumPulseLanes(snapshot);
  const tracks = snapshot.tracks.filter((track) => track.category !== 'drums');
  const [only] = tracks;
  if (only && tracks.length === 1) return singleTrackPulseLanes(only);
  return trackPulseLanes(tracks);
}

function drumPulseLanes(snapshot: VisualSnapshot): PulseLane[] {
  return snapshot.drumLanes.map((lane) => {
    const track = snapshot.tracks.find((candidate) => candidate.id === lane.trackId);
    const fallback = track ? `${track.name} ${midiToLabel(lane.pitch)}` : midiToLabel(lane.pitch);
    return {
      name: lane.label ?? fallback,
      hits: lane.hits.map((hit) => ({ t: hit.t, accent: hit.accent })),
    };
  });
}

function singleTrackPulseLanes(track: VisualTrack): PulseLane[] {
  const lanes: PulseLane[] = [
    {
      name: 'MELODY',
      hits: attackHits(track.notes.filter((note) => note.top)),
    },
  ];
  const accompaniment = track.notes.filter((note) => !note.top);
  if (accompaniment.length > 0) {
    lanes.push({ name: 'ACCOMP', hits: attackHits(accompaniment) });
  }
  if (track.sustain.length > 0) {
    lanes.push({
      name: 'PEDAL',
      hits: track.sustain.map((sustain) => ({ t: sustain.startSec, accent: false })),
    });
  }
  return lanes;
}

function trackPulseLanes(tracks: VisualTrack[]): PulseLane[] {
  const ordered = PULSE_PRIORITY.flatMap((category) =>
    tracks.filter((track) => track.category === category),
  );
  return ordered.slice(0, MAX_PULSE_LANES).map((track) => ({
    name: track.name,
    hits: attackHits(track.notes),
  }));
}

function attackHits(notes: readonly VisualNote[]): PulseHit[] {
  const velocities = new Map<number, number>();
  for (const note of notes) {
    velocities.set(note.startSec, Math.max(velocities.get(note.startSec) ?? 0, note.velocity));
  }
  return [...velocities.entries()]
    .sort(([left], [right]) => left - right)
    .map(([t, velocity]) => ({ t, accent: velocity >= ACCENT_VELOCITY }));
}
