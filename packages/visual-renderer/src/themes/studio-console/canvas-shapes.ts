import { TOKENS, type TimelineMeasures } from './tokens';

/** The visible time range of the scrolling timeline and its mapping to canvas X. */
export interface TimeAxis {
  /** Canvas X where the time area starts, right of the gutter. */
  left: number;
  measures: TimelineMeasures;
  width: number;
  startSec: number;
  endSec: number;
  playheadX: number;
  pxPerSec: number;
  toX(timeSec: number): number;
}

/** Creates the time axis that keeps `timeSec` at the playhead ratio. */
export function createTimeAxis(
  measures: TimelineMeasures,
  canvasWidth: number,
  timeSec: number,
): TimeAxis {
  const { playheadRatio } = TOKENS.timeline;
  const { windowSec, gutterWidth: left } = measures;
  const width = Math.max(1, canvasWidth - left);
  const startSec = timeSec - windowSec * playheadRatio;
  const pxPerSec = width / windowSec;
  return {
    left,
    measures,
    width,
    startSec,
    endSec: startSec + windowSec,
    playheadX: left + width * playheadRatio,
    pxPerSec,
    toX: (t) => left + (t - startSec) * pxPerSec,
  };
}

/** Shortens `text` with an ellipsis until it fits `maxWidth` in the current font. */
export function fitText(ctx: CanvasRenderingContext2D, text: string, maxWidth: number): string {
  if (ctx.measureText(text).width <= maxWidth) return text;
  let end = text.length;
  while (end > 1 && ctx.measureText(`${text.slice(0, end)}…`).width > maxWidth) end -= 1;
  return `${text.slice(0, end)}…`;
}

export function fillRoundedRect(
  ctx: CanvasRenderingContext2D,
  x: number,
  y: number,
  width: number,
  height: number,
  radius: number,
): void {
  traceRoundedRect(ctx, x, y, width, height, radius);
  ctx.fill();
}

export function strokeRoundedRect(
  ctx: CanvasRenderingContext2D,
  x: number,
  y: number,
  width: number,
  height: number,
  radius: number,
): void {
  traceRoundedRect(ctx, x, y, width, height, radius);
  ctx.stroke();
}

/** Fills a rectangle rounded only on its left side, used for black piano keys. */
export function fillLeftRoundedRect(
  ctx: CanvasRenderingContext2D,
  x: number,
  y: number,
  width: number,
  height: number,
  radius: number,
): void {
  const r = Math.min(radius, width / 2, height / 2);
  ctx.beginPath();
  ctx.moveTo(x + r, y);
  ctx.lineTo(x + width, y);
  ctx.lineTo(x + width, y + height);
  ctx.lineTo(x + r, y + height);
  ctx.quadraticCurveTo(x, y + height, x, y + height - r);
  ctx.lineTo(x, y + r);
  ctx.quadraticCurveTo(x, y, x + r, y);
  ctx.closePath();
  ctx.fill();
}

/** Strokes a horizontal hairline across `x1..x2` on the pixel grid. */
export function strokeHairline(
  ctx: CanvasRenderingContext2D,
  x1: number,
  x2: number,
  y: number,
  color: string,
): void {
  ctx.strokeStyle = color;
  ctx.lineWidth = 1;
  ctx.beginPath();
  ctx.moveTo(x1, Math.round(y) + 0.5);
  ctx.lineTo(x2, Math.round(y) + 0.5);
  ctx.stroke();
}

function traceRoundedRect(
  ctx: CanvasRenderingContext2D,
  x: number,
  y: number,
  width: number,
  height: number,
  radius: number,
): void {
  const r = Math.min(radius, width / 2, height / 2);
  ctx.beginPath();
  ctx.moveTo(x + r, y);
  ctx.lineTo(x + width - r, y);
  ctx.quadraticCurveTo(x + width, y, x + width, y + r);
  ctx.lineTo(x + width, y + height - r);
  ctx.quadraticCurveTo(x + width, y + height, x + width - r, y + height);
  ctx.lineTo(x + r, y + height);
  ctx.quadraticCurveTo(x, y + height, x, y + height - r);
  ctx.lineTo(x, y + r);
  ctx.quadraticCurveTo(x, y, x + r, y);
  ctx.closePath();
}
