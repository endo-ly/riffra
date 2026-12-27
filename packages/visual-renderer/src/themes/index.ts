import type { VisualThemeEntry } from '../types';
import { studioConsole } from './studio-console';

/** Every Showcase theme, in the order the pickers show them. The first is the default. */
export const VISUAL_THEMES: readonly [VisualThemeEntry, ...VisualThemeEntry[]] = [studioConsole];

/** The theme with `id`, or the default when the id is unknown. */
export function visualThemeEntry(id: string | null): VisualThemeEntry {
  return VISUAL_THEMES.find((theme) => theme.id === id) ?? VISUAL_THEMES[0];
}
