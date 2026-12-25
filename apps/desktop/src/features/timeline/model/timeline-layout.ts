import type {
  Arrangement,
  AudioClip,
  ClipId,
  MidiClip,
  ProjectTimebase,
  TrackId,
  WorkState,
} from '@/model/generated';
import type { TrackClips } from '@/model/session-read-model';
import { timelineObjectEndTick } from '@/model/clip-time';
import { ticksPerBeat, ticksPerBar } from '@/model/timebase';
import { barLabelInterval, showsBeatGrid } from '@/model/clip-grid';

/** Header column width, shared between the timeline geometry math and the CSS layout. */
export const TRACK_HEADER_WIDTH = 224;
/** Quarter-note width at 100% zoom: a 4/4 bar spans 96 px, so a dozen bars fit on screen. */
export const BASE_PIXELS_PER_QUARTER = 24;

export type TimelineTool = 'select' | 'split';
export type TrackSize = 'compact' | 'normal' | 'large';

export interface TimelineGridDensity {
  showBeats: boolean;
  subdivisionTicks: number | null;
  labelEveryBars: number;
}

interface TimelineAudioItem {
  key: string;
  clip: AudioClip;
  startTick: number;
  endTick: number;
}

interface TimelineMidiItem {
  key: string;
  clip: MidiClip;
  startTick: number;
  endTick: number;
}

export interface TrackTimeline {
  audioItems: readonly TimelineAudioItem[];
  midiItems: readonly TimelineMidiItem[];
  lanes: ReadonlyMap<string, number>;
  laneCount: number;
}

export function timelineGridDensity(
  timebase: ProjectTimebase,
  pixelsPerTick: number,
): TimelineGridDensity {
  const beatTicks = ticksPerBeat(timebase);
  const beatPixels = beatTicks * pixelsPerTick;
  const barPixels = ticksPerBar(timebase) * pixelsPerTick;

  return {
    showBeats: showsBeatGrid(beatPixels),
    subdivisionTicks: beatPixels >= 72 ? beatTicks / 4 : beatPixels >= 36 ? beatTicks / 2 : null,
    labelEveryBars: barLabelInterval(barPixels),
  };
}

function layoutClipLanes(clips: readonly { key: string; startTick: number; endTick: number }[]) {
  const laneEnds: number[] = [];
  const lanes = new Map<string, number>();
  for (const clip of [...clips].sort((left, right) => {
    const byStart = left.startTick - right.startTick;
    if (byStart !== 0) return byStart;
    const byEnd = left.endTick - right.endTick;
    if (byEnd !== 0) return byEnd;
    return left.key.localeCompare(right.key);
  })) {
    const end = clip.endTick;
    const openLane = laneEnds.findIndex((laneEnd) => laneEnd <= clip.startTick);
    const lane = openLane < 0 ? laneEnds.length : openLane;
    laneEnds[lane] = end;
    lanes.set(clip.key, lane);
  }
  return { lanes, count: Math.max(1, laneEnds.length) };
}

/** Lays out the overlapping clips of one track. */
export function buildTrackTimeline(clips: TrackClips, timebase: ProjectTimebase): TrackTimeline {
  const audioItems = clips.audio.map((clip): TimelineAudioItem => ({
    key: `audio:${clip.id}`,
    clip,
    startTick: clip.startTick,
    endTick: timelineObjectEndTick(clip, timebase),
  }));
  const midiItems = clips.midi.map((clip): TimelineMidiItem => ({
    key: `midi:${clip.id}`,
    clip,
    startTick: clip.startTick,
    endTick: timelineObjectEndTick(clip, timebase),
  }));
  const layout = layoutClipLanes([...audioItems, ...midiItems]);
  return { audioItems, midiItems, lanes: layout.lanes, laneCount: layout.count };
}

/** Splits clip IDs by the track that holds the clip. */
export function clipIdsByTrack(
  clipIds: readonly ClipId[],
  clipsByTrack: ReadonlyMap<TrackId, TrackClips>,
): ReadonlyMap<TrackId, ReadonlySet<ClipId>> {
  const included = new Set(clipIds);
  return new Map(
    [...clipsByTrack].map(([trackId, { audio, midi }]) => [
      trackId,
      new Set([...audio, ...midi].map((clip) => clip.id).filter((id) => included.has(id))),
    ]),
  );
}

export function trackLaneHeight(size: TrackSize) {
  return size === 'compact' ? 50 : size === 'large' ? 96 : 76;
}

/** Timeline width in ticks: the content extent padded by two bars, at least sixteen bars. */
export function timelineLengthTicks(
  arrangement: Arrangement,
  work: WorkState,
  timebase: ProjectTimebase,
) {
  const barTicks = ticksPerBar(timebase);
  let contentEnd = Math.max(work.loopRange.startTick, work.loopRange.endTick);
  const include = (tick: number) => {
    contentEnd = Math.max(contentEnd, tick);
  };
  for (const clip of arrangement.audioClips) include(timelineObjectEndTick(clip, timebase));
  for (const clip of arrangement.midiClips) include(timelineObjectEndTick(clip, timebase));
  for (const lane of arrangement.automationLanes)
    for (const point of lane.points) include(point.tick);
  for (const marker of work.markers) include(marker.tick);
  if (work.punchRange) {
    include(work.punchRange.startTick);
    include(work.punchRange.endTick);
  }
  return Math.max(barTicks * 16, contentEnd + barTicks * 2);
}

/** Bar, beat and subdivision grid lines as one repeating background. */
export function timelineGridBackground(timebase: ProjectTimebase, pixelsPerTick: number) {
  const beatWidth = ticksPerBeat(timebase) * pixelsPerTick;
  const barWidth = ticksPerBar(timebase) * pixelsPerTick;
  const density = timelineGridDensity(timebase, pixelsPerTick);
  const layers = [
    `repeating-linear-gradient(90deg, var(--timeline-grid-bar) 0 1px, transparent 1px ${barWidth}px)`,
  ];
  if (density.showBeats) {
    layers.push(
      `repeating-linear-gradient(90deg, var(--timeline-grid-beat) 0 1px, transparent 1px ${beatWidth}px)`,
    );
  }
  if (density.subdivisionTicks) {
    const subdivisionWidth = density.subdivisionTicks * pixelsPerTick;
    layers.push(
      `repeating-linear-gradient(90deg, var(--timeline-grid-subdivision) 0 1px, transparent 1px ${subdivisionWidth}px)`,
    );
  }
  return layers.join(', ');
}

/** Tick range covered by the clips, or null when the arrangement holds no clip. */
export function clipExtentTicks(arrangement: Arrangement, timebase: ProjectTimebase) {
  const edges = [
    ...arrangement.audioClips.flatMap((clip) => [
      clip.startTick,
      timelineObjectEndTick(clip, timebase),
    ]),
    ...arrangement.midiClips.flatMap((clip) => [
      clip.startTick,
      timelineObjectEndTick(clip, timebase),
    ]),
  ];
  if (!edges.length) return null;
  return { startTick: Math.min(...edges), endTick: Math.max(...edges) };
}

/** Index a dragged track lands on when it is dropped on the row at `targetIndex`. */
export function reorderTargetIndex(sourceIndex: number, targetIndex: number, insertAfter: boolean) {
  if (insertAfter) return sourceIndex < targetIndex ? targetIndex : targetIndex + 1;
  return sourceIndex < targetIndex ? targetIndex - 1 : targetIndex;
}
