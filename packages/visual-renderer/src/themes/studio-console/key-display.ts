import { formatMusicSymbol, formatScaleLabel } from '../../format';
import type { VisualKey, VisualSnapshot } from '../../generated';
import { findSectionAt } from '../../query';

/** Names the key of the sounding section above the Circle of Fifths. */
export class KeyDisplayView {
  readonly element: HTMLElement;
  private readonly tonic: HTMLSpanElement;
  private readonly scale: HTMLSpanElement;
  private drawn: { key: VisualKey; tonic: string; scale: string } | null = null;

  constructor(doc: Document) {
    this.element = doc.createElement('div');
    this.element.className = 'sc-key';
    this.element.setAttribute('data-role', 'key');

    const name = doc.createElement('div');
    name.className = 'sc-key-name';
    this.tonic = doc.createElement('span');
    this.tonic.className = 'sc-key-tonic';
    this.tonic.setAttribute('data-role', 'key-tonic');
    this.scale = doc.createElement('span');
    this.scale.className = 'sc-key-scale';
    this.scale.setAttribute('data-role', 'key-scale');
    name.append(this.tonic, this.scale);

    this.element.append(name);
  }

  render(snapshot: VisualSnapshot, timeSec: number): void {
    const key = findSectionAt(snapshot, timeSec)?.key;
    this.element.hidden = !key;
    if (!key) {
      this.drawn = null;
      return;
    }

    const tonic = formatMusicSymbol(key.tonic);
    const scale = key.scale ? formatScaleLabel(key.scale) : '';
    const drawn = this.drawn;
    if (drawn && drawn.key === key && drawn.tonic === tonic && drawn.scale === scale) return;
    this.drawn = { key, tonic, scale };
    this.tonic.textContent = tonic;
    this.scale.textContent = scale;
  }
}
