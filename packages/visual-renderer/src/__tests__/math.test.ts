import { describe, expect, it } from 'vitest';
import { circleOfFifthsIndex, easeOutCubic, expDecay, lerpAngle } from '../math';

describe('circleOfFifths', () => {
  it('places pitch classes on the clockwise fifth circle', () => {
    expect(circleOfFifthsIndex(0)).toBe(0);
    expect(circleOfFifthsIndex(7)).toBe(1);
    expect(circleOfFifthsIndex(2)).toBe(2);
    expect(circleOfFifthsIndex(11)).toBe(5);
    expect(circleOfFifthsIndex(-1)).toBe(5);
  });
});

describe('expDecay', () => {
  it('decays only for elapsed time', () => {
    expect(expDecay(0, 3)).toBe(1);
    expect(expDecay(1, 1)).toBeCloseTo(Math.exp(-1));
    expect(expDecay(-0.01, 1)).toBe(0);
  });
});

describe('lerpAngle', () => {
  it('turns along the shorter arc across the wrap point', () => {
    expect(lerpAngle(3, -3, 0.5)).toBeCloseTo(Math.PI);
    expect(lerpAngle(0, Math.PI / 2, 0.5)).toBeCloseTo(Math.PI / 4);
    expect(lerpAngle(0, 1.5, 1)).toBeCloseTo(1.5);
  });
});

describe('easeOutCubic', () => {
  it('clamps its progress to the unit range', () => {
    expect(easeOutCubic(-1)).toBe(0);
    expect(easeOutCubic(0.5)).toBeCloseTo(0.875);
    expect(easeOutCubic(2)).toBe(1);
  });
});
