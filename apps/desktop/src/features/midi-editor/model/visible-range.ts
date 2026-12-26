import { LANE_LABEL_WIDTH } from './pitch-grid';
import { noteSpan } from './note-geometry';

const STEP_PIXELS = 512;

/** The span of the lane to render, in lane pixels. */
export interface VisibleRange {
  start: number;
  end: number;
}

/** The viewport's scroll position or width in whole steps, so small changes keep the range. */
export function toViewportStep(pixels: number) {
  return Math.floor(pixels / STEP_PIXELS);
}

/**
 * The lane span covering every viewport within the given steps, plus a step of
 * overscan on each side. The whole lane is visible until the width is measured.
 */
export function visibleLaneRange(scrollStep: number, widthStep: number | null): VisibleRange {
  if (widthStep === null) return { start: 0, end: Infinity };
  return {
    start: (scrollStep - 1) * STEP_PIXELS - LANE_LABEL_WIDTH,
    end: (scrollStep + widthStep + 3) * STEP_PIXELS - LANE_LABEL_WIDTH,
  };
}

export function isNoteInRange(
  note: { startTick: number; durationTicks: number },
  range: VisibleRange,
  pixelsPerTick: number,
) {
  const { left, width } = noteSpan(note.startTick, note.durationTicks, pixelsPerTick);
  return left <= range.end && left + width >= range.start;
}
