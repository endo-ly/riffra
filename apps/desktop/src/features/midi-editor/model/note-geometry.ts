import type { MidiNote } from '@/model/generated';
import { PITCH_HIGH, PITCH_LOW, pitchRowTop } from './pitch-grid';

const MIN_NOTE_WIDTH = 4;

interface Bounds {
  left: number;
  top: number;
  right: number;
  bottom: number;
}

export function isPitchInLane(pitch: number) {
  return pitch >= PITCH_LOW && pitch < PITCH_HIGH;
}

/** Horizontal placement of a note in the lane, in pixels. */
export function noteSpan(startTick: number, durationTicks: number, pixelsPerTick: number) {
  return {
    left: startTick * pixelsPerTick,
    width: Math.max(MIN_NOTE_WIDTH, durationTicks * pixelsPerTick),
  };
}

/** Placement of a note in the lane, in pixels. */
export function noteBox(
  pitch: number,
  startTick: number,
  durationTicks: number,
  pixelsPerTick: number,
  rowHeight: number,
) {
  return {
    ...noteSpan(startTick, durationTicks, pixelsPerTick),
    top: pitchRowTop(pitch, rowHeight),
    height: rowHeight - 1,
  };
}

/** Returns the ids of the notes whose boxes touch `bounds`, given in lane pixels. */
export function noteIdsInBounds(
  notes: readonly MidiNote[],
  bounds: Bounds,
  pixelsPerTick: number,
  rowHeight: number,
): string[] {
  return notes
    .filter((note) => {
      if (!isPitchInLane(note.note)) return false;
      const box = noteBox(note.note, note.startTick, note.durationTicks, pixelsPerTick, rowHeight);
      return (
        box.left + box.width >= bounds.left &&
        box.left <= bounds.right &&
        box.top + box.height >= bounds.top &&
        box.top <= bounds.bottom
      );
    })
    .map((note) => note.id);
}
