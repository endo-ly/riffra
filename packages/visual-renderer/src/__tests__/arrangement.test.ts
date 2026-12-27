import { expect, it } from 'vitest';
import { chooseArrangement } from '../themes/studio-console/arrangement';

it.each([
  ['16:9', 390, 700, 'wide'],
  ['9:16', 1200, 700, 'vertical'],
  ['free', 1200, 420, 'wide'],
  ['free', 1200, 419, 'short'],
  ['free', 320, 419, 'short'],
  ['free', 320, 480, 'stacked'],
  ['free', 599, 700, 'stacked'],
  ['free', 600, 700, 'wide'],
  ['free', 500, 480, 'wide'],
] as const)('arranges %s in %d x %d as %s', (layout, width, height, arrangement) => {
  expect(chooseArrangement(layout, { width, height })).toBe(arrangement);
});
