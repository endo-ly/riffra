import { describe, expect, it } from 'vitest';
import type {
  TrackId,
  VisualChord,
  VisualNote,
  VisualSection,
  VisualSnapshot,
  VisualTempo,
  VisualTrack,
} from '../generated';
import { derivePulseLanes, findChordIndexAt, findSectionAt, findTempoAt } from '../query';

function snapshot(overrides: Partial<VisualSnapshot> = {}): VisualSnapshot {
  return {
    schemaVersion: 1,
    title: 'Test',
    durationSec: 16,
    tempos: [],
    meters: [],
    beats: [],
    sections: [],
    chords: [],
    tracks: [],
    drumLanes: [],
    ...overrides,
  };
}

function tempo(t: number, bpm: number): VisualTempo {
  return { t, bpm };
}

function section(name: string, startSec: number, endSec: number): VisualSection {
  return { name, occurrence: 1, startSec, endSec };
}

function chord(startSec: number, endSec: number, rootPc?: number): VisualChord {
  return {
    startSec,
    endSec,
    symbol: 'C',
    tonesPc: [0, 4, 7],
    ...(rootPc === undefined ? {} : { rootPc }),
  };
}

function note(startSec: number, midi: number, velocity = 100, top = true): VisualNote {
  return { startSec, endSec: startSec + 0.25, midi, velocity, top };
}

function track(
  id: string,
  name: string,
  category: VisualTrack['category'],
  notes: VisualNote[] = [],
  sustain: VisualTrack['sustain'] = [],
): VisualTrack {
  return { id: id as TrackId, name, category, notes, sustain };
}

describe('time queries', () => {
  const times = snapshot({
    tempos: [tempo(0, 120), tempo(10, 90)],
    sections: [section('intro', 0, 8), section('verse', 8, 16)],
  });

  it('finds the last tempo at or before an instant', () => {
    expect(findTempoAt(times, -1)).toBeNull();
    expect(findTempoAt(times, 0)?.bpm).toBe(120);
    expect(findTempoAt(times, 9.99)?.bpm).toBe(120);
    expect(findTempoAt(times, 10)?.bpm).toBe(90);
    expect(findTempoAt(times, 99)?.bpm).toBe(90);
  });

  it('finds the section sounding at an instant', () => {
    expect(findSectionAt(times, -1)).toBeNull();
    expect(findSectionAt(times, 0)?.name).toBe('intro');
    expect(findSectionAt(times, 8)?.name).toBe('verse');
    expect(findSectionAt(times, 99)?.name).toBe('verse');
  });
});

describe('findChordIndexAt', () => {
  const progression = snapshot({
    chords: [chord(0, 2, 0), chord(2, 4, 2), chord(8, 12, 9)],
  });

  it('finds the chord that started last, even after it ended', () => {
    expect(findChordIndexAt(progression, -1)).toBe(-1);
    expect(findChordIndexAt(progression, 2)).toBe(1);
    expect(findChordIndexAt(progression, 6)).toBe(1);
    expect(findChordIndexAt(progression, 99)).toBe(2);
  });
});

describe('derivePulseLanes', () => {
  it('uses the drum lanes when the snapshot has them', () => {
    const drums = snapshot({
      tracks: [track('kit', 'Drums', 'drums', [note(0, 36)])],
      drumLanes: [
        {
          trackId: 'kit' as TrackId,
          pitch: 36,
          label: 'kick',
          hits: [{ t: 0, bar: 1, step: 0, velocity: 120, accent: true }],
        },
        {
          trackId: 'kit' as TrackId,
          pitch: 38,
          hits: [{ t: 0.5, bar: 1, step: 2, velocity: 96, accent: false }],
        },
      ],
    });

    expect(derivePulseLanes(drums)).toEqual([
      {
        name: 'kick',
        hits: [{ t: 0, accent: true }],
      },
      {
        name: 'Drums D2',
        hits: [{ t: 0.5, accent: false }],
      },
    ]);
  });

  it('splits the single non-drum track into melody, accompaniment, and pedal', () => {
    const solo = snapshot({
      tracks: [
        track(
          'keys',
          'Keys',
          'lead',
          [
            note(0, 72, 100, true),
            note(1, 74, 120, true),
            note(0, 60, 96, false),
            note(0, 64, 112, false),
          ],
          [{ startSec: 0.5, endSec: 1 }],
        ),
      ],
    });

    expect(derivePulseLanes(solo)).toEqual([
      {
        name: 'MELODY',
        hits: [
          { t: 0, accent: false },
          { t: 1, accent: true },
        ],
      },
      { name: 'ACCOMP', hits: [{ t: 0, accent: true }] },
      { name: 'PEDAL', hits: [{ t: 0.5, accent: false }] },
    ]);
  });

  it('orders multiple tracks by category and keeps four lanes', () => {
    const band = snapshot({
      tracks: [
        track('vocal', 'Vocal', 'vocal', [note(0, 72)]),
        track('lead', 'Lead', 'lead', [note(1, 76)]),
        track('arp', 'Arp', 'arp', [note(2, 79)]),
        track('chords', 'Chords', 'chords', [note(3, 64)]),
        track('bass', 'Bass', 'bass', [note(4, 40)]),
      ],
    });

    const lanes = derivePulseLanes(band);

    expect(lanes.map((lane) => lane.name)).toEqual(['Bass', 'Chords', 'Arp', 'Lead']);
    expect(derivePulseLanes(band)).toEqual(lanes);
  });
});
