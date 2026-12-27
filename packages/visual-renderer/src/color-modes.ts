import type { ColorMode } from './types';

/** What note colors can stand for, in the order the pickers show them. */
export const COLOR_MODES: readonly { readonly value: ColorMode; readonly label: string }[] = [
  { value: 'track', label: 'Track' },
  { value: 'harmony', label: 'Harmony' },
  { value: 'velocity', label: 'Velocity' },
];
