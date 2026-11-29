import { clamp01, expDecay } from '../../math';
import { fillRoundedRect, strokeRoundedRect, type TimeAxis } from './canvas-shapes';
import { TOKENS, type GlowColor } from './tokens';

/** How strongly a block stands out from its neighbors while resting. */
type BlockPresence = 'normal' | 'emphasized' | 'recessed';

/** One timed block on the timeline, such as a note or a drum hit. */
export interface LitBlock {
  startSec: number;
  endSec: number;
  /** Vertical center and the tallest height the block may take. */
  centerY: number;
  maxHeight: number;
  style: GlowColor;
  /** Resting opacity before the playhead lights the block. */
  baseAlpha: number;
  presence: BlockPresence;
}

/**
 * Draws a block that lights up as the playhead passes it: an attack bloom, a
 * bright core and border while sounding, a flare on the playhead, and an
 * afterglow once released. Every value derives from `timeSec`.
 */
export function drawLitBlock(
  ctx: CanvasRenderingContext2D,
  block: LitBlock,
  axis: TimeAxis,
  timeSec: number,
): void {
  const { timeline, decay } = TOKENS;
  const right = axis.left + axis.width;
  const x1 = axis.toX(block.startSec);
  const x2 = axis.toX(block.endSec);
  const drawX = Math.max(axis.left - 4, x1);
  const drawW = Math.min(right + 4, Math.max(x2, x1 + 3)) - drawX;
  if (drawW <= 0) return;

  const sounding = timeSec >= block.startSec && timeSec <= block.endSec;
  const passed = timeSec > block.endSec;
  const attackGlow =
    timeSec >= block.startSec ? expDecay(timeSec - block.startSec, decay.attackGlowRate) : 0;
  const afterglow = passed ? expDecay(timeSec - block.endSec, decay.afterglowRate) : 0;
  const energy = clamp01(Math.max(attackGlow, sounding ? 0.88 : 0, afterglow * 0.55));
  const emphasized = block.presence === 'emphasized';

  const heightScale = sounding
    ? emphasized
      ? 0.98
      : 0.9
    : emphasized
      ? 0.88
      : block.presence === 'recessed'
        ? 0.62
        : 0.78;
  const height = Math.max(3, block.maxHeight * heightScale);
  const y = block.centerY - height / 2;
  const radius = Math.min(timeline.noteCornerRadius, height / 2);
  const temporalPresence = sounding ? 1 : passed ? 0.44 + afterglow * 0.42 : 0.62;

  if (energy > 0.04) {
    const pad = 3 + attackGlow * 7 + (sounding ? 2 : 0);
    ctx.save();
    ctx.globalAlpha = clamp01(energy * (emphasized ? 0.72 : 0.56));
    ctx.fillStyle = block.style.glow;
    fillRoundedRect(ctx, drawX - pad / 2, y - pad / 2, drawW + pad, height + pad, radius + 2);
    ctx.restore();
  }

  ctx.save();
  ctx.globalAlpha = clamp01(block.baseAlpha * temporalPresence + energy * 0.28);
  ctx.fillStyle = block.style.fill;
  fillRoundedRect(ctx, drawX, y, drawW, height, radius);

  if (sounding || attackGlow > 0.08) {
    ctx.globalAlpha = clamp01(0.32 + attackGlow * 0.62);
    ctx.fillStyle = block.style.core;
    fillRoundedRect(
      ctx,
      drawX + 1,
      y + 1,
      Math.max(1, drawW - 2),
      Math.max(1.5, height * 0.48),
      Math.max(1, radius - 1),
    );
  }

  ctx.globalAlpha = clamp01((sounding ? 0.96 : passed ? 0.35 : 0.55) + (emphasized ? 0.1 : 0));
  ctx.strokeStyle = sounding ? block.style.core : block.style.stroke;
  ctx.lineWidth = sounding || emphasized ? 1.4 : 0.9;
  strokeRoundedRect(ctx, drawX, y, drawW, height, radius);
  ctx.restore();

  const playheadX = axis.playheadX;
  if ((sounding || attackGlow > 0.06) && x1 <= playheadX + 4 && x2 >= playheadX - 18) {
    const strength = Math.max(attackGlow, sounding ? 0.45 : 0);
    const flareRadius = 7 + strength * 14;
    ctx.save();
    ctx.globalAlpha = clamp01(strength * 0.85);
    const flare = ctx.createRadialGradient(
      playheadX,
      block.centerY,
      0.5,
      playheadX,
      block.centerY,
      flareRadius,
    );
    flare.addColorStop(0, block.style.core);
    flare.addColorStop(0.4, block.style.glow);
    flare.addColorStop(1, timeline.playhead.flareEdge);
    ctx.fillStyle = flare;
    ctx.beginPath();
    ctx.arc(playheadX, block.centerY, flareRadius, 0, Math.PI * 2);
    ctx.fill();
    ctx.restore();
  }
}
