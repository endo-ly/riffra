/** Clamps a value into `0..1`. */
export function clamp01(value: number): number {
  return Math.min(1, Math.max(0, value));
}

/** Returns the clockwise circle-of-fifths slot of a pitch class, `C = 0`. */
export function circleOfFifthsIndex(pc: number): number {
  const pitchClass = ((pc % 12) + 12) % 12;
  return (pitchClass * 7) % 12;
}

/** Returns the remaining fraction of a value decaying at `rate` per second. */
export function expDecay(dt: number, rate: number): number {
  return dt >= 0 ? Math.exp(-dt * rate) : 0;
}

/** Returns the circle-of-fifths angle of a pitch class, `C` at twelve o'clock. */
export function circleOfFifthsAngle(pc: number): number {
  return -Math.PI / 2 + circleOfFifthsIndex(pc) * (Math.PI / 6);
}

/** Returns `toRad - fromRad` wrapped into `-π..π`, the shorter way around. */
export function shortestAngle(fromRad: number, toRad: number): number {
  const turn = Math.PI * 2;
  return ((((toRad - fromRad + Math.PI) % turn) + turn) % turn) - Math.PI;
}

/** Interpolates two angles along the shorter turn. */
export function lerpAngle(fromRad: number, toRad: number, t: number): number {
  return fromRad + shortestAngle(fromRad, toRad) * t;
}

/** Eases a `0..1` progress out of a cubic curve, clamping it first. */
export function easeOutCubic(t: number): number {
  return 1 - (1 - clamp01(t)) ** 3;
}
