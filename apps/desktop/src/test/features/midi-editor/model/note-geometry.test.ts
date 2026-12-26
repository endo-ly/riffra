import { describe, expect, it } from 'vitest';
import type { MidiNote } from '@/model/generated';
import { noteIdsInBounds } from '@/features/midi-editor/model/note-geometry';

function note(id: string, startTick: number, durationTicks: number): MidiNote {
  return { id, note: 126, startTick, durationTicks, velocity: 96, channel: 1 };
}

describe('noteIdsInBounds', () => {
  // At 0.1 px/tick and 12 px rows the notes span y 12 to 23.
  const notes = [note('short', 100, 10), note('long', 500, 1_000)];

  it.each([
    { edge: 'left of the long note', x: [40, 50], y: [15, 20], ids: ['long'] },
    { edge: 'right of the 4 px minimum width', x: [14, 20], y: [15, 20], ids: ['short'] },
    { edge: 'past the minimum width', x: [14.5, 20], y: [15, 20], ids: [] },
    { edge: 'bottom', x: [0, 200], y: [23, 40], ids: ['short', 'long'] },
    { edge: 'the gap below the row', x: [0, 200], y: [23.5, 40], ids: [] },
    { edge: 'top', x: [0, 200], y: [0, 12], ids: ['short', 'long'] },
  ])('selects the notes touched at the edge: $edge', ({ x, y, ids }) => {
    // Act
    const selected = noteIdsInBounds(
      notes,
      { left: x[0]!, right: x[1]!, top: y[0]!, bottom: y[1]! },
      0.1,
      12,
    );

    // Assert
    expect(selected).toEqual(ids);
  });
});
