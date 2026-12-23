import { asTrackId, asDeviceId } from '@/model/ids';
import { describe, expect, it } from 'vitest';
import {
  formatBarRange,
  formatGroupSubject,
  formatGroupSummary,
} from '@/features/history/model/change-label';
import type { ChangeGroup, HistoryDiff, LocatedChange } from '@/model/generated';
import { defaultSession } from '@/native/preview/fixtures';

const BAR_TICKS = 3840;

function makeDiff(changes: LocatedChange[], groups: ChangeGroup[], ppq = 960): HistoryDiff {
  const rev = { number: 1, createdAtMs: 0, origin: 'agent' as const, action: 'edit' };
  return { from: rev, to: { ...rev, number: 2 }, ppq, changes, groups };
}

describe('change-label', () => {
  it('formats bar ranges as single bars, multi-bar spans, and end-of-song spans', () => {
    // Arrange
    const timebase = defaultSession().arrangement.timebase;

    // Act & Assert
    expect(formatBarRange({ startTick: 8 * BAR_TICKS, endTick: 12 * BAR_TICKS }, timebase)).toBe(
      'Bars 9–12',
    );
    expect(formatBarRange({ startTick: 2 * BAR_TICKS, endTick: 3 * BAR_TICKS }, timebase)).toBe(
      'Bar 3',
    );
    expect(
      formatBarRange({ startTick: 32 * BAR_TICKS, endTick: 40 * BAR_TICKS }, timebase, {
        songEndTick: 40 * BAR_TICKS,
      }),
    ).toBe('Bars 33–end');
    expect(
      formatBarRange({ startTick: 8 * 1920, endTick: 16 * 1920 }, timebase, { diffPpq: 480 }),
    ).toBe('Bars 9–16');
  });

  it('formats note, gain, tempo, and device summaries from one label source', () => {
    // Arrange
    const session = defaultSession();
    session.arrangement.tracks = [
      {
        id: asTrackId('track:bass'),
        name: 'Bass',
        kind: 'instrument',
        gainDb: -4,
        pan: 0,
        panLaw: 'equalPower',
        externalAudioSourceTrackIds: [],
        instrument: {
          id: asDeviceId('inst:bass'),
          name: 'Sub Bass',
          bypassed: false,
          midi: { transposeSemitones: 0, playableNotes: null, keyswitches: [] },
          source: {
            type: 'internal',
            definitionJson: '{}',
            resource: { type: 'builtInPreset', presetId: 'sub' },
          },
        },
        effects: [
          {
            id: asDeviceId('fx:reverb'),
            name: 'Reverb',
            bypassed: true,
            source: {
              type: 'vst3',
              path: 'Reverb.vst3',
              parameterValues: [],
              disabledPlaceholder: false,
            },
          },
        ],
      },
    ];
    const range = { startTick: 0, endTick: 4 * BAR_TICKS };
    const changes: LocatedChange[] = [
      {
        subject: { kind: 'track', trackId: asTrackId('track:bass'), name: 'Bass' },
        kind: 'modified',
        fields: [{ field: 'gainDb', before: -6, after: -4 }],
        range,
      },
      {
        subject: { kind: 'timebase' },
        kind: 'modified',
        fields: [
          {
            field: 'tempoChanges',
            before: [{ tick: 0, bpm: 120 }],
            after: [
              { tick: 0, bpm: 120 },
              { tick: 32 * BAR_TICKS, bpm: 124 },
            ],
          },
        ],
        range: { startTick: 32 * BAR_TICKS, endTick: 40 * BAR_TICKS },
      },
      {
        subject: {
          kind: 'device',
          owner: { kind: 'track', trackId: asTrackId('track:bass') },
          deviceId: asDeviceId('inst:bass'),
          name: 'Sub Bass',
        },
        kind: 'modified',
        fields: [{ field: 'identifier', before: 'old', after: 'sub' }],
        range,
      },
      {
        subject: {
          kind: 'device',
          owner: { kind: 'track', trackId: asTrackId('track:bass') },
          deviceId: asDeviceId('fx:reverb'),
          name: 'Reverb',
        },
        kind: 'modified',
        fields: [{ field: 'bypassed', before: false, after: true }],
        range,
      },
    ];
    const groups: ChangeGroup[] = [
      {
        trackId: asTrackId('track:bass'),
        range,
        changes: [],
        notesAdded: 1,
        notesRemoved: 0,
        notesModified: 2,
      },
      {
        trackId: asTrackId('track:bass'),
        range,
        changes: [0],
        notesAdded: 0,
        notesRemoved: 0,
        notesModified: 0,
      },
      {
        trackId: null,
        range: changes[1]!.range,
        changes: [1],
        notesAdded: 0,
        notesRemoved: 0,
        notesModified: 0,
      },
      {
        trackId: asTrackId('track:bass'),
        range,
        changes: [2],
        notesAdded: 0,
        notesRemoved: 0,
        notesModified: 0,
      },
      {
        trackId: asTrackId('track:bass'),
        range,
        changes: [3],
        notesAdded: 0,
        notesRemoved: 0,
        notesModified: 0,
      },
    ];
    const diff = makeDiff(changes, groups);

    // Act & Assert
    expect(formatGroupSubject(groups[0]!, diff, session)).toBe('Bass');
    expect(formatGroupSummary(groups[0]!, diff, session)).toBe('1 added, 2 changed');
    expect(formatGroupSummary(groups[1]!, diff, session)).toBe('Gain −6 → −4 dB');
    expect(formatGroupSubject(groups[2]!, diff, session)).toBe('Tempo');
    expect(formatGroupSummary(groups[2]!, diff, session)).toBe('120 → 124 BPM');
    expect(formatGroupSummary(groups[3]!, diff, session)).toBe('Instrument replaced');
    expect(formatGroupSummary(groups[4]!, diff, session)).toBe('Reverb bypassed');
  });

  it('labels a native effect parameter edit by its device', () => {
    // Arrange
    const session = defaultSession();
    session.arrangement.mixer.masterEffects = [
      {
        id: asDeviceId('fx:eq'),
        name: 'EQ',
        bypassed: false,
        source: { type: 'internal', effectType: { kind: 'eq' }, params: {} },
      },
    ];
    const change: LocatedChange = {
      subject: {
        kind: 'device',
        owner: { kind: 'master' },
        deviceId: asDeviceId('fx:eq'),
        name: 'EQ',
      },
      kind: 'modified',
      fields: [
        {
          field: 'parameters',
          before: { output_db: 0 },
          after: { output_db: 3 },
        },
      ],
      range: { startTick: 0, endTick: 4 * BAR_TICKS },
    };
    const groups: ChangeGroup[] = [
      {
        trackId: null,
        range: change.range,
        changes: [0],
        notesAdded: 0,
        notesRemoved: 0,
        notesModified: 0,
      },
    ];
    const diff = makeDiff([change], groups);

    // Act & Assert
    expect(formatGroupSubject(groups[0]!, diff, session)).toBe('Master');
    expect(formatGroupSummary(groups[0]!, diff, session)).toBe('EQ parameters changed');
  });
});
