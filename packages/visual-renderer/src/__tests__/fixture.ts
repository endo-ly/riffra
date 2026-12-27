import type { TrackId, VisualSnapshot } from '../generated';

export interface ReportedSize {
  contentRect: { width: number; height: number };
}

export function buildFixture(overrides: Partial<VisualSnapshot> = {}): VisualSnapshot {
  return {
    schemaVersion: 1,
    title: 'Midnight Console',
    durationSec: 12,
    tempos: [{ t: 0, bpm: 120 }],
    meters: [{ t: 0, bar: 1, numerator: 4, denominator: 4 }],
    beats: [
      { t: 0, bar: 1, beat: 1, downbeat: true },
      { t: 0.5, bar: 1, beat: 2, downbeat: false },
      { t: 1.0, bar: 1, beat: 3, downbeat: false },
      { t: 1.5, bar: 1, beat: 4, downbeat: false },
      { t: 2.0, bar: 2, beat: 1, downbeat: true },
      { t: 2.5, bar: 2, beat: 2, downbeat: false },
      { t: 3.0, bar: 2, beat: 3, downbeat: false },
      { t: 3.5, bar: 2, beat: 4, downbeat: false },
      { t: 4.0, bar: 3, beat: 1, downbeat: true },
      { t: 4.5, bar: 3, beat: 2, downbeat: false },
      { t: 5.0, bar: 3, beat: 3, downbeat: false },
      { t: 5.5, bar: 3, beat: 4, downbeat: false },
    ],
    sections: [
      {
        name: 'Intro',
        occurrence: 1,
        startSec: 0,
        endSec: 4,
        key: { tonic: 'D', scale: 'aeolian', tonicPc: 2, scalePcs: [0, 2, 4, 5, 7, 9, 10] },
      },
      {
        name: 'Chorus',
        occurrence: 1,
        startSec: 4,
        endSec: 12,
        key: { tonic: 'F', scale: 'ionian', tonicPc: 5, scalePcs: [0, 2, 4, 5, 7, 9, 10] },
      },
    ],
    chords: [
      {
        startSec: 0,
        endSec: 2,
        symbol: 'Dm9',
        degree: 'Im9',
        rootPc: 2,
        tonesPc: [2, 5, 9, 0, 4],
      },
      {
        startSec: 2,
        endSec: 4,
        symbol: 'Bbmaj7(#11)',
        degree: 'bVImaj7(#11)',
        rootPc: 10,
        tonesPc: [10, 2, 5, 9, 4],
      },
      {
        startSec: 4,
        endSec: 6,
        symbol: 'Fmaj7',
        rootPc: 5,
        tonesPc: [5, 9, 0, 4],
      },
    ],
    tracks: [
      {
        id: 'piano' as TrackId,
        name: 'Grand Piano',
        category: 'lead',
        notes: [
          { startSec: 0, endSec: 1.5, midi: 74, velocity: 112, chordRole: 'root', top: true },
          { startSec: 0, endSec: 1.5, midi: 62, velocity: 78, chordRole: 'chordTone', top: false },
          { startSec: 2.0, endSec: 3.5, midi: 76, velocity: 96, chordRole: 'tension', top: true },
          { startSec: 4.0, endSec: 5.5, midi: 77, velocity: 104, chordRole: 'nonChord', top: true },
        ],
        sustain: [{ startSec: 0, endSec: 3.8 }],
      },
    ],
    drumLanes: [],
    ...overrides,
  };
}
