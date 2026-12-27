import { formatMusicSymbol } from '../../format';
import type { VisualChord } from '../../generated';
import { clamp01 } from '../../math';
import { fillRoundedRect, type TimeAxis } from './canvas-shapes';
import { TOKENS } from './tokens';

const BLOCK_INSET_X = 2;
const BLOCK_INSET_Y = 5;
const LABEL_PADDING = 10;
const UNDERLINE_HEIGHT = 2;

/**
 * Draws the chords as blocks on the timeline axis, so chord changes line up
 * with the bar lines and the notes below them.
 */
export function drawChordLane(
  ctx: CanvasRenderingContext2D,
  chords: readonly VisualChord[],
  top: number,
  height: number,
  axis: TimeAxis,
  timeSec: number,
): void {
  const { accent, text, typography } = TOKENS;
  const { chordLane } = TOKENS.timeline;
  const blockTop = top + BLOCK_INSET_Y;
  const blockHeight = height - BLOCK_INSET_Y * 2;
  const baseline = blockTop + blockHeight / 2 + 4.5;

  for (const chord of chords) {
    if (chord.endSec <= axis.startSec) continue;
    if (chord.startSec >= axis.endSec) break;

    const x1 = axis.toX(chord.startSec) + BLOCK_INSET_X;
    const blockWidth = axis.toX(chord.endSec) - BLOCK_INSET_X - x1;
    if (blockWidth <= 0) continue;

    const active = timeSec >= chord.startSec && timeSec < chord.endSec;
    const passed = timeSec >= chord.endSec;

    ctx.save();
    ctx.fillStyle = active ? chordLane.activeFill : chordLane.fill;
    fillRoundedRect(ctx, x1, blockTop, blockWidth, blockHeight, 4);

    if (active) {
      const underlineY = blockTop + blockHeight - UNDERLINE_HEIGHT;
      const progress = clamp01((timeSec - chord.startSec) / (chord.endSec - chord.startSec));
      ctx.fillStyle = chordLane.underlineTrack;
      ctx.fillRect(x1, underlineY, blockWidth, UNDERLINE_HEIGHT);
      ctx.fillStyle = chordLane.underline;
      ctx.fillRect(x1, underlineY, blockWidth * progress, UNDERLINE_HEIGHT);
    }

    // Labels stay readable while a chord scrolls under the gutter.
    ctx.beginPath();
    ctx.rect(x1, blockTop, blockWidth, blockHeight);
    ctx.clip();
    const symbol = formatMusicSymbol(chord.symbol);
    const degree = chord.degree ? formatMusicSymbol(chord.degree) : undefined;
    const labelX = Math.max(x1, axis.left) + LABEL_PADDING;
    ctx.font = `600 13px ${typography.sans}`;
    ctx.fillStyle = active ? accent.amberBright : passed ? text.muted : text.primary;
    const primary = degree ?? symbol;
    ctx.fillText(primary, labelX, baseline);
    if (degree) {
      const symbolX = labelX + ctx.measureText(primary).width + 7;
      ctx.font = `500 11px ${typography.sans}`;
      const fits = symbolX + ctx.measureText(symbol).width <= x1 + blockWidth;
      if (fits || !axis.measures.fitLabels) {
        ctx.fillStyle = active ? text.secondary : text.muted;
        ctx.fillText(symbol, symbolX, baseline);
      }
    }
    ctx.restore();
  }
}
