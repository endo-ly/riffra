export type ScrollAxis = 'scrollLeft' | 'scrollTop';

/** Where the followed playhead sits, as a share of the viewport width. */
export const FOLLOW_LINE_RATIO = 0.32;

/**
 * Reads whether the viewport has to scroll to follow the playhead, and where to.
 * A manual scroll pauses the follow until the playhead leaves the viewport.
 */
export function readFollowScroll(
  viewport: HTMLElement,
  playheadX: number,
  pausedRef: { current: boolean },
): number | null {
  const left = viewport.scrollLeft;
  const width = viewport.clientWidth;
  if (playheadX < left || playheadX > left + width) pausedRef.current = false;
  const followOffset = width * FOLLOW_LINE_RATIO;
  if (pausedRef.current || (playheadX >= left && playheadX < left + followOffset)) return null;
  const maximum = Math.max(0, viewport.scrollWidth - width);
  const target = Math.min(maximum, Math.max(0, playheadX - followOffset));
  // The browser scrolls by whole device pixels.
  const snapped = Math.round(target * devicePixelRatio) / devicePixelRatio;
  return Math.abs(snapped - left) < 1 ? null : snapped;
}

/** Applies a scroll read by `readFollowScroll`, marked as non-user driven. */
export function writeFollowScroll(
  viewport: HTMLElement,
  scrollLeft: number,
  programmaticRef: { current: boolean },
): void {
  programmaticRef.current = true;
  viewport.scrollLeft = scrollLeft;
}

/** Scrolls one axis programmatically and marks the scroll as non-user driven. */
export function applyProgrammaticScroll(
  element: HTMLElement,
  axis: ScrollAxis,
  target: number,
  ref: { current: boolean },
): void {
  const clamped = Math.max(0, target);
  if (Math.round(clamped) === Math.round(element[axis])) return;
  ref.current = true;
  element[axis] = clamped;
}
