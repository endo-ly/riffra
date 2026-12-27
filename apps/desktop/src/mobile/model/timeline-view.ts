/** Width of the fixed track column, in pixels. */
export const TRACK_COLUMN_WIDTH = 112;
/** Space kept to the right of the song's end, in pixels. */
export const SONG_END_PADDING = 12;

/** The narrowest time Edit opens with; a longer song then starts wider than the lanes. */
const MIN_OPENING_PIXELS_PER_QUARTER = 2;
const MAX_PIXELS_PER_QUARTER = 96;
/** Share of the lanes the playhead crosses before the view turns to the next page. */
const PAGE_TURN_RATIO = 0.8;
const MOMENTUM_MS = 325;

/** The horizontal part of the view: where the lanes start and how wide time is drawn. */
export interface TimelineView {
  readonly scrollLeft: number;
  readonly pixelsPerQuarter: number;
}

/** Two fingers on the lanes, measured from the lanes' left edge. */
export interface PinchPoint {
  readonly centerX: number;
  readonly distance: number;
}

/** The time widths Edit opens with and can be narrowed to, for a song of `songQuarters`. */
export function fitTimeWidth(
  laneWidth: number,
  songQuarters: number,
): { readonly opening: number; readonly narrowest: number } {
  const wholeSong = Math.max(1, laneWidth - SONG_END_PADDING) / Math.max(1, songQuarters);
  return {
    opening: Math.min(MAX_PIXELS_PER_QUARTER, Math.max(MIN_OPENING_PIXELS_PER_QUARTER, wholeSong)),
    narrowest: Math.min(MIN_OPENING_PIXELS_PER_QUARTER, wholeSong),
  };
}

/** The view after a pinch, with the time that was between the fingers still between them. */
export function pinchView(
  start: TimelineView,
  from: PinchPoint,
  to: PinchPoint,
  narrowest: number,
): TimelineView {
  const pixelsPerQuarter = Math.min(
    MAX_PIXELS_PER_QUARTER,
    Math.max(narrowest, (start.pixelsPerQuarter * to.distance) / Math.max(1, from.distance)),
  );
  const quarter = (start.scrollLeft + from.centerX) / start.pixelsPerQuarter;
  return { scrollLeft: Math.max(0, quarter * pixelsPerQuarter - to.centerX), pixelsPerQuarter };
}

export interface FollowInput {
  /** Playhead position in the lanes, in pixels from the song's start. */
  readonly playheadX: number;
  readonly scrollLeft: number;
  readonly laneWidth: number;
  readonly maxScrollLeft: number;
  /** Whether the user moved the view away and the playhead has not come back into it. */
  readonly released: boolean;
}

/** Whether the view still leaves the playhead alone, and the scroll that turns the page. */
export function followPlayhead({
  playheadX,
  scrollLeft,
  laneWidth,
  maxScrollLeft,
  released,
}: FollowInput): { readonly released: boolean; readonly scrollLeft: number | null } {
  const offset = playheadX - scrollLeft;
  const visible = offset >= 0 && offset <= laneWidth;
  if (released && !visible) return { released: true, scrollLeft: null };
  if (visible && offset < laneWidth * PAGE_TURN_RATIO) return { released: false, scrollLeft: null };
  const target = Math.min(maxScrollLeft, Math.max(0, playheadX));
  return { released: false, scrollLeft: Math.abs(target - scrollLeft) < 1 ? null : target };
}

/** Distance a flick has carried the view after `elapsedMs`, for a speed in pixels per ms. */
export function momentumDistance(velocity: number, elapsedMs: number): number {
  return velocity * MOMENTUM_MS * (1 - Math.exp(-elapsedMs / MOMENTUM_MS));
}

/** Whether a flick has slowed to a stop after `elapsedMs`. */
export function momentumEnded(velocity: number, elapsedMs: number): boolean {
  return Math.abs(velocity) * Math.exp(-elapsedMs / MOMENTUM_MS) < 0.05;
}
