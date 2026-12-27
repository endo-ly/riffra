import type { VisualSnapshot, VisualSustain, VisualTrack } from '../../generated';
import type { ViewState } from '../../types';
import type { Arrangement } from './arrangement';
import { indexDrumLanes } from './drum-lanes';
import { TOKENS, type TimelineMeasures } from './tokens';
import {
  canvasXToTimeSec,
  drawPianoRollFrame,
  type IndexedNote,
  type PianoRollSnapshotCache,
} from './piano-roll-canvas';

/**
 * Manages the timeline canvas DOM, snapshot indexing, and click-to-seek,
 * delegating pure Canvas 2D rendering to `drawPianoRollFrame`.
 */
export class PianoRollView {
  readonly element: HTMLElement;
  /** Resolves on the first size measurement, or once the view is unmounted. */
  readonly measured: Promise<void>;
  private readonly canvasWrap: HTMLDivElement;
  private readonly canvas: HTMLCanvasElement;
  private readonly requestRender: () => void;
  private readonly resizeObserver: ResizeObserver | null;
  private markMeasured: () => void = () => undefined;

  private cache: PianoRollSnapshotCache | null = null;
  private canvasSize: { width: number; height: number } | null = null;
  private lastMeasures: TimelineMeasures = TOKENS.timeline.measures.wide;
  private lastTimeSec = 0;
  private lastDurationSec = 0;
  private currentOnSeek: ((timeSec: number) => void) | undefined;

  private readonly handleClick: (event: MouseEvent) => void;

  constructor(doc: Document, requestRender: () => void) {
    this.requestRender = requestRender;
    this.element = doc.createElement('section');
    this.element.className = 'sc-piano-panel';
    this.element.setAttribute('data-role', 'piano-roll');

    this.canvasWrap = doc.createElement('div');
    this.canvasWrap.className = 'sc-piano-canvas-wrap';

    this.canvas = doc.createElement('canvas');
    this.canvas.className = 'sc-piano-canvas';
    this.canvas.dataset.seekable = 'false';
    this.canvasWrap.appendChild(this.canvas);

    this.element.append(this.canvasWrap);

    this.measured = new Promise((resolve) => {
      this.markMeasured = resolve;
    });
    this.resizeObserver =
      typeof ResizeObserver === 'undefined'
        ? null
        : new ResizeObserver((entries) => {
            const entry = entries[0];
            if (!entry) return;
            const width = Math.round(entry.contentRect.width);
            const height = Math.round(entry.contentRect.height);
            if (width <= 0 || height <= 0) return;
            this.canvasSize = { width, height };
            this.requestRender();
            this.markMeasured();
          });
    if (this.resizeObserver) {
      this.resizeObserver.observe(this.canvasWrap);
    } else {
      this.markMeasured();
    }

    this.handleClick = (event: MouseEvent) => {
      const onSeek = this.currentOnSeek;
      if (!onSeek) return;
      const rect = this.canvas.getBoundingClientRect();
      if (rect.width <= 0) return;
      const logicalWidth = this.canvasSize?.width ?? rect.width;
      const logicalX = ((event.clientX - rect.left) / rect.width) * logicalWidth;
      onSeek(
        canvasXToTimeSec(
          this.lastMeasures,
          logicalX,
          logicalWidth,
          this.lastTimeSec,
          this.lastDurationSec,
        ),
      );
    };

    this.canvas.addEventListener('click', this.handleClick);
  }

  updateSnapshot(snapshot: VisualSnapshot): void {
    const nonDrumTracks = melodicTracks(snapshot);
    const notes: IndexedNote[] = [];
    const sustains: VisualSustain[] = [];
    let minNoteMidi = Number.POSITIVE_INFINITY;
    let maxNoteMidi = Number.NEGATIVE_INFINITY;
    let maxNoteDurationSec = 0;
    let maxSustainDurationSec = 0;

    for (const [trackIndex, track] of nonDrumTracks.entries()) {
      for (const note of track.notes) {
        notes.push({ note, trackIndex, category: track.category });
        const durationSec = note.endSec - note.startSec;
        if (durationSec > maxNoteDurationSec) maxNoteDurationSec = durationSec;
        if (note.midi < minNoteMidi) minNoteMidi = note.midi;
        if (note.midi > maxNoteMidi) maxNoteMidi = note.midi;
      }
      for (const sustain of track.sustain) {
        sustains.push(sustain);
        const durationSec = sustain.endSec - sustain.startSec;
        if (durationSec > maxSustainDurationSec) maxSustainDurationSec = durationSec;
      }
    }

    // Both lists are searched by start time on every frame that draws them.
    notes.sort((left, right) => left.note.startSec - right.note.startSec);
    sustains.sort((left, right) => left.startSec - right.startSec);

    const { defaultMinMidi, defaultMaxMidi, pitchPadding, minPitchSpan } = TOKENS.timeline;
    let minMidi: number = defaultMinMidi;
    let maxMidi: number = defaultMaxMidi;
    if (notes.length > 0) {
      minMidi = Math.max(0, minNoteMidi - pitchPadding);
      maxMidi = Math.min(127, maxNoteMidi + pitchPadding);
      const span = maxMidi - minMidi;
      if (span < minPitchSpan) {
        const deficit = minPitchSpan - span;
        const padLow = Math.floor(deficit / 2);
        const padHigh = deficit - padLow;
        minMidi = Math.max(0, minMidi - padLow);
        maxMidi = Math.min(127, maxMidi + padHigh);
      }
    }

    const [soloTrack] = nonDrumTracks;
    const isSoloEmphasis =
      nonDrumTracks.length === 1 && !!soloTrack?.notes.some((note) => !note.top);

    this.cache = {
      snapshot,
      notes,
      sustains,
      maxNoteDurationSec,
      maxSustainDurationSec,
      drumLanes: indexDrumLanes(snapshot),
      minMidi,
      maxMidi,
      isSoloEmphasis,
    };
  }

  render(
    snapshot: VisualSnapshot,
    timeSec: number,
    state: ViewState,
    arrangement: Arrangement,
  ): void {
    if (!this.cache || this.cache.snapshot !== snapshot) {
      this.updateSnapshot(snapshot);
    }
    const cache = this.cache;
    if (!cache) return;

    this.lastMeasures = TOKENS.timeline.measures[arrangement];
    this.lastTimeSec = timeSec;
    this.lastDurationSec = snapshot.durationSec;
    this.currentOnSeek = state.onSeek;
    this.canvas.dataset.seekable = state.onSeek ? 'true' : 'false';

    const ctx = this.canvas.getContext('2d');
    if (!ctx) return;

    const { width, height } = this.measureCanvas();
    // The backing store follows the screen's pixels: device pixel ratio times any CSS zoom.
    const scale = Math.max(1, window.devicePixelRatio || 1) * (this.canvas.currentCSSZoom || 1);
    const backingWidth = Math.round(width * scale);
    const backingHeight = Math.round(height * scale);

    if (this.canvas.width !== backingWidth || this.canvas.height !== backingHeight) {
      this.canvas.width = backingWidth;
      this.canvas.height = backingHeight;
    }

    ctx.save();
    ctx.scale(scale, scale);
    drawPianoRollFrame(ctx, width, height, cache, this.lastMeasures, timeSec, state.colorMode);
    ctx.restore();
  }

  unmount(): void {
    this.resizeObserver?.disconnect();
    this.markMeasured();
    this.canvas.removeEventListener('click', this.handleClick);
    this.currentOnSeek = undefined;
    this.cache = null;
  }

  /** Returns the canvas size, measuring it once before the observer takes over. */
  private measureCanvas(): { width: number; height: number } {
    this.canvasSize ??= {
      width: Math.max(1, Math.round(this.canvasWrap.clientWidth)),
      height: Math.max(1, Math.round(this.canvasWrap.clientHeight)),
    };
    return this.canvasSize;
  }
}

/** Returns the tracks drawn on the piano roll, in the order that picks their colors. */
export function melodicTracks(snapshot: VisualSnapshot): VisualTrack[] {
  return snapshot.tracks.filter((track) => track.category !== 'drums');
}
