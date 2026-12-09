import { midiToLabel } from '../../format';
import type { VisualNote, VisualSnapshot, VisualSustain, VisualTrack } from '../../generated';
import { findFirstAtOrAfter } from '../../query';
import type { ColorMode } from '../../types';
import {
  createTimeAxis,
  fillLeftRoundedRect,
  fillRoundedRect,
  strokeHairline,
  type TimeAxis,
} from './canvas-shapes';
import { drawChordLane } from './chord-lane';
import { drawDrumLanes, type IndexedDrumLane } from './drum-lanes';
import { drawLitBlock } from './lit-block';
import { type GlowColor, TOKENS, velocityColor } from './tokens';

const BLACK_KEY_PCS = new Set([1, 3, 6, 8, 10]);
const BLACK_KEY_RATIO = 0.62;

export interface IndexedNote {
  note: VisualNote;
  trackIndex: number;
  category: VisualTrack['category'];
}

export interface PianoRollSnapshotCache {
  snapshot: VisualSnapshot;
  /** Notes and sustains sorted by start time, with the longest of each. */
  notes: IndexedNote[];
  sustains: VisualSustain[];
  maxNoteDurationSec: number;
  maxSustainDurationSec: number;
  drumLanes: IndexedDrumLane[];
  minMidi: number;
  maxMidi: number;
  isSoloEmphasis: boolean;
}

/** Vertical bands of the timeline, top to bottom. */
interface TimelineBands {
  chordTop: number;
  chordHeight: number;
  rollTop: number;
  rollBottom: number;
  sustainTop: number;
  sustainHeight: number;
  drumTop: number;
  drumHeight: number;
}

/** Pitch rows of the piano roll. */
interface PitchGrid {
  rowHeight: number;
  midiToY(midi: number): number;
}

/** Converts a click X coordinate on the timeline canvas to a clamped song time in seconds. */
export function canvasXToTimeSec(
  offsetX: number,
  canvasWidth: number,
  timeSec: number,
  durationSec: number,
): number {
  const axis = createTimeAxis(TOKENS.timeline.gutterWidth, canvasWidth, timeSec);
  const rawTime = axis.startSec + (offsetX - axis.left) / axis.pxPerSec;
  return Math.min(Math.max(rawTime, 0), Math.max(0, durationSec));
}

/**
 * Draws one deterministic frame of the timeline: bar ruler, chord lane, piano
 * roll, CC64 lane, and rhythm rows, all on one scrolling time axis.
 */
export function drawPianoRollFrame(
  ctx: CanvasRenderingContext2D,
  width: number,
  height: number,
  cache: PianoRollSnapshotCache,
  timeSec: number,
  colorMode: ColorMode,
): void {
  const { surface, line } = TOKENS;
  const axis = createTimeAxis(TOKENS.timeline.gutterWidth, width, timeSec);
  const bands = layoutBands(cache, height);
  const pitch = createPitchGrid(cache, bands);

  ctx.fillStyle = surface.base;
  ctx.fillRect(0, 0, width, height);
  ctx.fillStyle = surface.sunken;
  ctx.fillRect(axis.left, bands.rollTop, axis.width, bands.rollBottom - bands.rollTop);

  drawKeyboard(ctx, cache, axis, bands, pitch, width);

  ctx.save();
  ctx.beginPath();
  ctx.rect(axis.left, 0, axis.width, height);
  ctx.clip();
  drawBeatGrid(ctx, cache, axis, bands, height);
  if (bands.chordHeight > 0) {
    drawChordLane(ctx, cache.snapshot.chords, bands.chordTop, bands.chordHeight, axis, timeSec);
  }
  drawPlayheadWash(ctx, axis, bands);
  drawNotes(ctx, cache, axis, pitch, timeSec, colorMode);
  ctx.restore();

  if (bands.sustainHeight > 0) drawSustainLane(ctx, cache, bands, axis, timeSec);
  if (bands.drumHeight > 0) {
    drawDrumLanes(ctx, cache.drumLanes, bands.drumTop, bands.drumHeight, axis, timeSec);
  }

  strokeHairline(ctx, 0, width, bands.rollTop, line.panel);
  if (bands.sustainHeight > 0) strokeHairline(ctx, 0, width, bands.sustainTop, line.panel);
  if (bands.drumHeight > 0) strokeHairline(ctx, 0, width, bands.drumTop, line.panel);
  ctx.strokeStyle = line.panel;
  ctx.lineWidth = 1;
  ctx.beginPath();
  ctx.moveTo(axis.left - 0.5, 0);
  ctx.lineTo(axis.left - 0.5, height);
  ctx.stroke();

  drawPlayhead(ctx, axis, height);
}

function layoutBands(cache: PianoRollSnapshotCache, height: number): TimelineBands {
  const layout = TOKENS.timeline;
  const chordHeight = cache.snapshot.chords.length > 0 ? layout.chordLaneHeight : 0;
  const drumHeight =
    cache.drumLanes.length > 0
      ? Math.min(
          cache.drumLanes.length * layout.drumRowMaxHeight,
          Math.floor(height * layout.drumAreaMaxRatio),
        )
      : 0;
  const sustainHeight = cache.sustains.length > 0 ? layout.sustainLaneHeight : 0;
  const drumTop = height - drumHeight;
  const sustainTop = drumTop - sustainHeight;
  const rollTop = layout.rulerHeight + chordHeight;
  return {
    chordTop: layout.rulerHeight,
    chordHeight,
    rollTop,
    rollBottom: Math.max(rollTop + 20, sustainTop),
    sustainTop,
    sustainHeight,
    drumTop,
    drumHeight,
  };
}

function createPitchGrid(cache: PianoRollSnapshotCache, bands: TimelineBands): PitchGrid {
  const pitchCount = Math.max(1, cache.maxMidi - cache.minMidi + 1);
  const rowHeight = (bands.rollBottom - bands.rollTop) / pitchCount;
  return {
    rowHeight,
    midiToY: (midi) => bands.rollBottom - (midi - cache.minMidi + 1) * rowHeight,
  };
}

/** Draws the keyboard in the gutter and the black-key bands and octave lines across the roll. */
function drawKeyboard(
  ctx: CanvasRenderingContext2D,
  cache: PianoRollSnapshotCache,
  axis: TimeAxis,
  bands: TimelineBands,
  pitch: PitchGrid,
  width: number,
): void {
  const { typography } = TOKENS;
  const { keyboard, grid } = TOKENS.timeline;
  const keyWidth = axis.left - 1;
  const blackKeyWidth = Math.round(keyWidth * BLACK_KEY_RATIO);
  const blackKeyX = keyWidth - blackKeyWidth;
  const { rowHeight, midiToY } = pitch;

  ctx.fillStyle = keyboard.white;
  ctx.fillRect(0, bands.rollTop, keyWidth, bands.rollBottom - bands.rollTop);

  for (let midi = cache.minMidi; midi <= cache.maxMidi; midi += 1) {
    const y = midiToY(midi);
    const pc = ((midi % 12) + 12) % 12;

    if (BLACK_KEY_PCS.has(pc)) {
      ctx.fillStyle = grid.blackKeyBand;
      ctx.fillRect(axis.left, y, axis.width, rowHeight);
      ctx.fillStyle = keyboard.black;
      fillLeftRoundedRect(
        ctx,
        blackKeyX,
        y + Math.max(0.5, rowHeight * 0.08),
        blackKeyWidth,
        Math.max(3, rowHeight * 0.8),
        2,
      );
    } else {
      strokeHairline(ctx, 0, keyWidth, y + rowHeight - 1, keyboard.seam);
    }

    if (pc === 0) {
      strokeHairline(ctx, axis.left, width, y + rowHeight, grid.octaveLine);
      ctx.fillStyle = keyboard.label;
      ctx.font = `600 ${Math.min(9, Math.max(7, rowHeight * 1.1)).toFixed(1)}px ${typography.mono}`;
      ctx.textBaseline = 'middle';
      ctx.fillText(midiToLabel(midi), 4, y + rowHeight / 2);
      ctx.textBaseline = 'alphabetic';
    }
  }
}

/** Draws bar and beat lines across every band, with bar numbers in the ruler. */
function drawBeatGrid(
  ctx: CanvasRenderingContext2D,
  cache: PianoRollSnapshotCache,
  axis: TimeAxis,
  bands: TimelineBands,
  height: number,
): void {
  const { text, typography } = TOKENS;
  const { grid } = TOKENS.timeline;
  const beats = cache.snapshot.beats;
  ctx.font = `500 10px ${typography.mono}`;
  for (
    let index = findFirstAtOrAfter(beats, axis.startSec);
    index < beats.length && beats[index].t <= axis.endSec;
    index += 1
  ) {
    const beat = beats[index];
    const x = Math.round(axis.toX(beat.t)) + 0.5;
    ctx.strokeStyle = beat.downbeat ? grid.barLine : grid.beatLine;
    ctx.lineWidth = 1;
    ctx.beginPath();
    ctx.moveTo(x, beat.downbeat ? 0 : bands.rollTop);
    ctx.lineTo(x, height);
    ctx.stroke();

    if (beat.downbeat) {
      ctx.fillStyle = text.muted;
      ctx.fillText(String(beat.bar), x + 6, 15);
    }
  }
}

function drawPlayheadWash(
  ctx: CanvasRenderingContext2D,
  axis: TimeAxis,
  bands: TimelineBands,
): void {
  const washWidth = Math.max(36, axis.width * 0.06);
  ctx.save();
  ctx.translate(axis.playheadX - washWidth, bands.rollTop);
  ctx.fillStyle = playheadWashGradient(ctx, washWidth);
  ctx.fillRect(0, 0, washWidth, bands.rollBottom - bands.rollTop);
  ctx.restore();
}

const washGradients = new WeakMap<
  CanvasRenderingContext2D,
  { width: number; gradient: CanvasGradient }
>();

/** The playhead wash depends only on its width, so its gradient is built once per canvas. */
function playheadWashGradient(ctx: CanvasRenderingContext2D, width: number): CanvasGradient {
  const cached = washGradients.get(ctx);
  if (cached?.width === width) return cached.gradient;
  const { playhead } = TOKENS.timeline;
  const gradient = ctx.createLinearGradient(0, 0, width, 0);
  gradient.addColorStop(0, playhead.washEdge);
  gradient.addColorStop(1, playhead.wash);
  washGradients.set(ctx, { width, gradient });
  return gradient;
}

/** Index of the first sorted item whose start time is at or after `timeSec`. */
function findFirstStarting<T>(
  items: readonly T[],
  timeSec: number,
  startSec: (item: T) => number,
): number {
  let low = 0;
  let high = items.length;
  while (low < high) {
    const middle = Math.floor((low + high) / 2);
    if (startSec(items[middle]) < timeSec) low = middle + 1;
    else high = middle;
  }
  return low;
}

function drawNotes(
  ctx: CanvasRenderingContext2D,
  cache: PianoRollSnapshotCache,
  axis: TimeAxis,
  pitch: PitchGrid,
  timeSec: number,
  colorMode: ColorMode,
): void {
  const { categoryAlpha, timeline } = TOKENS;
  const notes = cache.notes;
  for (
    let index = findFirstStarting(
      notes,
      axis.startSec - cache.maxNoteDurationSec,
      (item) => item.note.startSec,
    );
    index < notes.length && notes[index].note.startSec <= axis.endSec;
    index += 1
  ) {
    const { note, trackIndex, category } = notes[index];
    if (note.endSec < axis.startSec) continue;

    const highlighted =
      cache.isSoloEmphasis && (note.top || note.velocity >= timeline.soloVelocityThreshold);
    const recessed = cache.isSoloEmphasis && !highlighted;
    drawLitBlock(
      ctx,
      {
        startSec: note.startSec,
        endSec: note.endSec,
        centerY: pitch.midiToY(note.midi) + pitch.rowHeight / 2,
        maxHeight: pitch.rowHeight,
        style: resolveNoteColor(note, trackIndex, colorMode),
        baseAlpha:
          (recessed ? 0.48 : categoryAlpha[category]) * (0.72 + (note.velocity / 127) * 0.28),
        presence: highlighted ? 'emphasized' : recessed ? 'recessed' : 'normal',
      },
      axis,
      timeSec,
    );
  }
}

function drawSustainLane(
  ctx: CanvasRenderingContext2D,
  cache: PianoRollSnapshotCache,
  bands: TimelineBands,
  axis: TimeAxis,
  timeSec: number,
): void {
  const { text, typography } = TOKENS;
  const { sustain: sustainColor } = TOKENS.timeline;
  const top = bands.sustainTop;
  const height = bands.sustainHeight;
  const barTop = top + 7;
  const barHeight = Math.max(4, height - 14);
  const sustains = cache.sustains;

  for (
    let index = findFirstStarting(
      sustains,
      axis.startSec - cache.maxSustainDurationSec,
      (sustain) => sustain.startSec,
    );
    index < sustains.length && sustains[index].startSec <= axis.endSec;
    index += 1
  ) {
    const sustain = sustains[index];
    if (sustain.endSec < axis.startSec) continue;
    const x = axis.toX(sustain.startSec);
    const barWidth = axis.toX(sustain.endSec) - x;
    if (barWidth <= 0) continue;
    const active = timeSec >= sustain.startSec && timeSec <= sustain.endSec;
    ctx.fillStyle = active ? sustainColor.activeFill : sustainColor.fill;
    fillRoundedRect(ctx, x, barTop, barWidth, barHeight, 2);
  }

  ctx.fillStyle = text.muted;
  ctx.font = `600 9px ${typography.mono}`;
  ctx.textBaseline = 'middle';
  ctx.fillText('PED', 8, top + height / 2);
  ctx.textBaseline = 'alphabetic';
}

function drawPlayhead(ctx: CanvasRenderingContext2D, axis: TimeAxis, height: number): void {
  const { playhead } = TOKENS.timeline;
  const x = axis.playheadX;
  ctx.save();
  ctx.strokeStyle = playhead.glow;
  ctx.lineWidth = 5;
  ctx.beginPath();
  ctx.moveTo(x, 0);
  ctx.lineTo(x, height);
  ctx.stroke();

  ctx.strokeStyle = playhead.line;
  ctx.lineWidth = 1.5;
  ctx.beginPath();
  ctx.moveTo(x, 0);
  ctx.lineTo(x, height);
  ctx.stroke();

  ctx.fillStyle = playhead.line;
  ctx.beginPath();
  ctx.moveTo(x - 5, 0);
  ctx.lineTo(x + 5, 0);
  ctx.lineTo(x, 7);
  ctx.closePath();
  ctx.fill();
  ctx.restore();
}

function resolveNoteColor(note: VisualNote, trackIndex: number, colorMode: ColorMode): GlowColor {
  if (colorMode === 'harmony') {
    return note.chordRole ? TOKENS.harmony[note.chordRole] : TOKENS.harmony.fallback;
  }
  if (colorMode === 'velocity') {
    return velocityColor(note.velocity);
  }
  return TOKENS.tracks[trackIndex % TOKENS.tracks.length];
}
