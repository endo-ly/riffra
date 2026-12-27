import type { VisualLayout } from '../../types';

/**
 * How the parts of the theme are placed:
 *
 * - `wide`: the timeline with the full side column on its right.
 * - `short`: the timeline with only the key and the Circle of Fifths on its right.
 * - `stacked`: the key and the Circle of Fifths in a low band above the timeline.
 * - `vertical`: the vertical video, everything on one centered axis.
 */
export type Arrangement = 'wide' | 'short' | 'stacked' | 'vertical';

/** Below this height the full side column does not fit. */
const SHORT_BELOW_HEIGHT = 420;
/** Below this width an upright frame has no room beside the timeline. */
const STACKED_BELOW_WIDTH = 600;

export interface ContainerSize {
  readonly width: number;
  readonly height: number;
}

/**
 * Chooses the arrangement for a layout. Only `free` follows the size of the
 * container, which is null until the container has one.
 */
export function chooseArrangement(layout: VisualLayout, size: ContainerSize | null): Arrangement {
  if (layout === '9:16') return 'vertical';
  if (layout === '16:9' || !size) return 'wide';
  const { width, height } = size;
  if (height < SHORT_BELOW_HEIGHT) return 'short';
  return height > width && width < STACKED_BELOW_WIDTH ? 'stacked' : 'wide';
}
