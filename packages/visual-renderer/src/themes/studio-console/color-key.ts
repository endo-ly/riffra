import type { VisualSnapshot } from '../../generated';
import type { ColorMode, ViewState } from '../../types';
import { TOKENS, VELOCITY_RAMP } from './tokens';
import { melodicTracks } from './piano-roll';

const MAX_LEGEND_ITEMS = TOKENS.tracks.length;

const COLOR_MODES: readonly { value: ColorMode; label: string }[] = [
  { value: 'track', label: 'Track' },
  { value: 'harmony', label: 'Harmony' },
  { value: 'velocity', label: 'Velocity' },
];

interface LegendItemNodes {
  item: HTMLLIElement;
  swatch: HTMLSpanElement;
  label: HTMLSpanElement;
}

/**
 * Explains the piano-roll note colors and, when the host allows it, chooses
 * what those colors mean.
 */
export class ColorKeyView {
  readonly element: HTMLElement;
  private readonly modeSelect: HTMLSelectElement;
  private readonly legendItems: LegendItemNodes[] = [];
  private readonly handleChange: () => void;
  private currentOnColorModeChange: ((mode: ColorMode) => void) | undefined;
  private lastLegendKey = '';

  constructor(doc: Document) {
    this.element = doc.createElement('div');
    this.element.className = 'sc-color-key';
    this.element.setAttribute('data-role', 'color-key');

    this.modeSelect = doc.createElement('select');
    this.modeSelect.className = 'sc-color-mode';
    this.modeSelect.setAttribute('aria-label', 'Color Mode');
    for (const option of COLOR_MODES) {
      const node = doc.createElement('option');
      node.value = option.value;
      node.textContent = option.label;
      this.modeSelect.appendChild(node);
    }
    this.handleChange = () => {
      this.currentOnColorModeChange?.(this.modeSelect.value as ColorMode);
    };
    this.modeSelect.addEventListener('change', this.handleChange);

    const legend = doc.createElement('ul');
    legend.className = 'sc-legend';
    for (let index = 0; index < MAX_LEGEND_ITEMS; index += 1) {
      const item = doc.createElement('li');
      item.className = 'sc-legend-item';
      item.hidden = true;
      const swatch = doc.createElement('span');
      swatch.className = 'sc-legend-swatch';
      const label = doc.createElement('span');
      item.append(swatch, label);
      legend.appendChild(item);
      this.legendItems.push({ item, swatch, label });
    }

    this.element.append(this.modeSelect, legend);
  }

  render(snapshot: VisualSnapshot, state: ViewState): void {
    this.currentOnColorModeChange = state.onColorModeChange;
    this.modeSelect.hidden = !state.onColorModeChange;
    this.modeSelect.value = state.colorMode;
    this.syncLegend(snapshot, state.colorMode);
  }

  unmount(): void {
    this.modeSelect.removeEventListener('change', this.handleChange);
    this.currentOnColorModeChange = undefined;
  }

  private syncLegend(snapshot: VisualSnapshot, colorMode: ColorMode): void {
    const tracks = melodicTracks(snapshot).slice(0, MAX_LEGEND_ITEMS);
    const key = `${colorMode}:${tracks.map((track) => track.name).join('|')}`;
    if (key === this.lastLegendKey) return;
    this.lastLegendKey = key;

    const entries = legendEntries(colorMode, tracks);
    for (let index = 0; index < this.legendItems.length; index += 1) {
      const node = this.legendItems[index];
      const entry = entries[index];
      node.item.hidden = !entry;
      if (!entry) continue;
      node.swatch.style.backgroundColor = entry.color;
      node.label.textContent = entry.label;
    }
  }
}

const HARMONY_LABELS = [
  ['root', 'Root'],
  ['chordTone', 'Chord'],
  ['tension', 'Tension'],
  ['nonChord', 'Passing'],
] as const;

const VELOCITY_LABELS = ['Soft', 'Medium', 'Strong', 'Peak'] as const;

function legendEntries(
  colorMode: ColorMode,
  tracks: readonly { name: string }[],
): { label: string; color: string }[] {
  if (colorMode === 'harmony') {
    return HARMONY_LABELS.map(([role, label]) => ({ label, color: TOKENS.harmony[role].fill }));
  }
  if (colorMode === 'velocity') {
    return VELOCITY_RAMP.map((color, index) => ({ label: VELOCITY_LABELS[index], color }));
  }
  return tracks.map((track, index) => ({
    label: track.name,
    color: TOKENS.tracks[index % TOKENS.tracks.length].fill,
  }));
}
