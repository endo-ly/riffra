import type { VisualSnapshot } from '../../generated';
import { derivePulseLanes, findFirstAtOrAfter, findTempoAt } from '../../query';
import { fitText, strokeHairline, type TimeAxis } from './canvas-shapes';
import { drawLitBlock } from './lit-block';
import { TOKENS } from './tokens';

/** Fraction of a sixteenth note that one hit block spans. */
const HIT_LENGTH_RATIO = 0.72;
/** Fraction of a row that a hit block may fill. */
const HIT_HEIGHT_RATIO = 0.7;
const HIT_MAX_HEIGHT = 14;
const LABEL_FONT_SIZE = 10;

interface IndexedHit {
  t: number;
  accent: boolean;
  /** Length of a sixteenth note at the hit, in seconds. */
  sixteenthSec: number;
}

/** One rhythm row of the timeline, with its hits in time order. */
export interface IndexedDrumLane {
  name: string;
  hits: IndexedHit[];
}

/** Indexes the rhythm rows once per snapshot so frames only scan visible hits. */
export function indexDrumLanes(snapshot: VisualSnapshot): IndexedDrumLane[] {
  return derivePulseLanes(snapshot).map((lane) => ({
    name: lane.name.replaceAll('_', ' ').toUpperCase(),
    hits: lane.hits
      .map((hit) => ({
        t: hit.t,
        accent: hit.accent,
        sixteenthSec: 15 / (findTempoAt(snapshot, hit.t)?.bpm ?? 120),
      }))
      .sort((a, b) => a.t - b.t),
  }));
}

/**
 * Draws the rhythm rows below the piano roll on the same time axis, labeling
 * each row in the gutter.
 */
export function drawDrumLanes(
  ctx: CanvasRenderingContext2D,
  lanes: readonly IndexedDrumLane[],
  top: number,
  height: number,
  axis: TimeAxis,
  timeSec: number,
): void {
  const { line, text, typography, categoryAlpha } = TOKENS;
  const { drums } = TOKENS.timeline;
  const rowHeight = height / lanes.length;
  const { labelInset, fitLabels } = axis.measures;
  const labelSize = fitLabels ? Math.min(LABEL_FONT_SIZE, rowHeight * 0.9) : LABEL_FONT_SIZE;

  ctx.font = `600 ${labelSize}px ${typography.sans}`;
  ctx.letterSpacing = '0.06em';
  ctx.textBaseline = 'middle';
  lanes.forEach((lane, index) => {
    const rowTop = top + rowHeight * index;
    if (index % 2 === 1) {
      ctx.fillStyle = drums.altRow;
      ctx.fillRect(axis.left, rowTop, axis.width, rowHeight);
    }
    if (index > 0) strokeHairline(ctx, axis.left, axis.left + axis.width, rowTop, line.faint);
    ctx.fillStyle = text.secondary;
    ctx.fillText(
      fitText(ctx, lane.name, axis.left - labelInset * 2),
      labelInset,
      rowTop + rowHeight / 2,
    );
  });
  ctx.letterSpacing = '0px';
  ctx.textBaseline = 'alphabetic';

  const rowHitHeight = Math.min(rowHeight * HIT_HEIGHT_RATIO, HIT_MAX_HEIGHT);

  ctx.save();
  ctx.beginPath();
  ctx.rect(axis.left, top, axis.width, height);
  ctx.clip();
  lanes.forEach((lane, index) => {
    const centerY = top + rowHeight * (index + 0.5);
    for (
      let cursor = findFirstAtOrAfter(lane.hits, axis.startSec - 1);
      cursor < lane.hits.length;
      cursor += 1
    ) {
      const hit = lane.hits[cursor];
      if (!hit || hit.t > axis.endSec) break;
      // Hits are instants: a block is at least as wide as it is tall, and
      // shrinks when sixteenths sit too close to tell apart.
      const sixteenthPx = hit.sixteenthSec * axis.pxPerSec;
      const size = Math.min(rowHitHeight, sixteenthPx * HIT_LENGTH_RATIO);
      drawLitBlock(
        ctx,
        {
          startSec: hit.t,
          endSec: hit.t + Math.max(hit.sixteenthSec * HIT_LENGTH_RATIO, size / axis.pxPerSec),
          centerY,
          maxHeight: size,
          style: hit.accent ? drums.accent : drums.regular,
          baseAlpha: categoryAlpha.drums,
          presence: hit.accent ? 'emphasized' : 'normal',
        },
        axis,
        timeSec,
      );
    }
  });
  ctx.restore();
}
