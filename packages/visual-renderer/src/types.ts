import type { VisualSnapshot } from './generated';

export type ColorMode = 'harmony' | 'velocity' | 'track';

export type VisualLayout = '16:9' | '9:16' | 'free';

/** Presentation choices the host controls without rebuilding the snapshot. */
export interface ViewState {
  colorMode: ColorMode;
  layout?: VisualLayout;
  /** Hides the theme header when the host already shows this information. */
  showHeader?: boolean;
  /** Reports a click position on the time axis so the host can seek. */
  onSeek?: (timeSec: number) => void;
  /** Allows the user to switch the color mode directly inside the visualizer. */
  onColorModeChange?: (mode: ColorMode) => void;
}

/** A self-contained renderer for one snapshot contract. */
export interface VisualTheme {
  readonly id: string;
  readonly name: string;
  readonly description: string;
  readonly supportedLayouts: readonly VisualLayout[];
  /**
   * Builds the theme inside `container`. The promise resolves once the fonts
   * are loaded and the timeline has been measured, so the next `render` draws
   * final pixels.
   */
  mount(container: HTMLElement, snapshot: VisualSnapshot): Promise<void>;
  updateSnapshot?(snapshot: VisualSnapshot): void;
  render(snapshot: VisualSnapshot, timeSec: number, state: ViewState): void;
  unmount(): void;
}
