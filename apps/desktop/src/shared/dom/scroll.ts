export type ScrollAxis = 'scrollLeft' | 'scrollTop';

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
