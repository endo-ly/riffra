import type { VisualSnapshot } from '../../generated';
import { findSectionAt, findTempoAt } from '../../query';
import type { ViewState, VisualLayout, VisualTheme } from '../../types';
import { CircleOfFifthsView } from './circle-of-fifths';
import { ColorKeyView } from './color-key';
import { STUDIO_CONSOLE_FONT_LOADS } from './fonts';
import { KeyDisplayView } from './key-display';
import { PianoRollView } from './piano-roll';
import { STUDIO_CONSOLE_STYLES } from './styles';

const SUPPORTED_LAYOUTS: readonly VisualLayout[] = ['16:9', '9:16', 'free'];

interface MountedInstance {
  styleEl: HTMLStyleElement;
  root: HTMLDivElement;
  header: HTMLElement;
  titleEl: HTMLHeadingElement;
  sectionPill: HTMLSpanElement;
  bpmPill: HTMLSpanElement;
  pianoRoll: PianoRollView;
  keyDisplay: KeyDisplayView;
  circleOfFifths: CircleOfFifthsView;
  colorKey: ColorKeyView;
  lastRender: {
    snapshot: VisualSnapshot;
    timeSec: number;
    state: ViewState;
  } | null;
}

/**
 * Creates a fresh `studio-console` theme instance.
 *
 * Useful when mounting multiple independent views concurrently without sharing
 * internal DOM handles.
 */
export function createStudioConsoleTheme(): VisualTheme {
  let mounted: MountedInstance | null = null;

  const renderInto = (
    instance: MountedInstance,
    snapshot: VisualSnapshot,
    timeSec: number,
    state: ViewState,
  ): void => {
    const layout = state.layout ?? 'free';
    instance.root.dataset.layout = layout;

    const showHeader = state.showHeader !== false;
    instance.header.hidden = !showHeader;
    if (showHeader) {
      instance.titleEl.textContent = snapshot.title || 'Untitled';
      const section = findSectionAt(snapshot, timeSec);
      const sectionName = section?.name;
      if (sectionName) {
        instance.sectionPill.textContent = sectionName;
        instance.sectionPill.hidden = false;
      } else {
        instance.sectionPill.textContent = '';
        instance.sectionPill.hidden = true;
      }

      const tempo = findTempoAt(snapshot, timeSec);
      if (tempo) {
        const bpm = Number.isInteger(tempo.bpm) ? String(tempo.bpm) : tempo.bpm.toFixed(1);
        instance.bpmPill.textContent = `${bpm} BPM`;
        instance.bpmPill.hidden = false;
      } else {
        instance.bpmPill.textContent = '';
        instance.bpmPill.hidden = true;
      }
    }

    instance.pianoRoll.render(snapshot, timeSec, state);
    instance.keyDisplay.render(snapshot, timeSec);
    instance.circleOfFifths.render(snapshot, timeSec);
    instance.colorKey.render(snapshot, state);
    instance.lastRender = { snapshot, timeSec, state };
  };

  const renderLastFrame = (): void => {
    if (!mounted?.lastRender) return;
    const { snapshot, timeSec, state } = mounted.lastRender;
    renderInto(mounted, snapshot, timeSec, state);
  };

  const unmount = (): void => {
    if (!mounted) return;
    mounted.pianoRoll.unmount();
    mounted.colorKey.unmount();
    mounted.root.remove();
    mounted.styleEl.remove();
    mounted = null;
  };

  return {
    id: 'studio-console',
    name: 'Studio Console',
    description:
      'Dark studio visualizer with one scrolling timeline of chords, notes, sustain, and rhythm beside a Circle of Fifths.',
    supportedLayouts: SUPPORTED_LAYOUTS,

    mount(container: HTMLElement, snapshot: VisualSnapshot): Promise<void> {
      if (mounted) unmount();

      const doc = container.ownerDocument;
      const styleEl = doc.createElement('style');
      styleEl.setAttribute('data-theme', 'studio-console');
      styleEl.textContent = STUDIO_CONSOLE_STYLES;

      const root = doc.createElement('div');
      root.className = 'sc-root';
      root.dataset.theme = 'studio-console';
      root.dataset.layout = 'free';

      // Header
      const header = doc.createElement('header');
      header.className = 'sc-header';
      header.setAttribute('data-role', 'header');

      const titleEl = doc.createElement('h1');
      titleEl.className = 'sc-title';
      titleEl.textContent = snapshot.title || 'Untitled';

      const meta = doc.createElement('div');
      meta.className = 'sc-header-meta';

      const sectionPill = doc.createElement('span');
      sectionPill.className = 'sc-meta-pill';
      sectionPill.setAttribute('data-role', 'header-section');
      sectionPill.hidden = true;

      const bpmPill = doc.createElement('span');
      bpmPill.className = 'sc-meta-pill';
      bpmPill.setAttribute('data-role', 'header-bpm');
      bpmPill.hidden = true;

      meta.append(sectionPill, bpmPill);
      header.append(titleEl, meta);

      // Subviews
      const pianoRoll = new PianoRollView(doc, renderLastFrame);
      const keyDisplay = new KeyDisplayView(doc);
      const circleOfFifths = new CircleOfFifthsView(doc);
      const colorKey = new ColorKeyView(doc);

      pianoRoll.updateSnapshot(snapshot);

      const main = doc.createElement('div');
      main.className = 'sc-main';
      const side = doc.createElement('aside');
      side.className = 'sc-side';
      side.append(keyDisplay.element, circleOfFifths.element, colorKey.element);
      main.append(pianoRoll.element, side);

      const frame = doc.createElement('div');
      frame.className = 'sc-frame';
      frame.append(header, main);
      root.append(frame);
      container.append(styleEl, root);

      const instance: MountedInstance = {
        styleEl,
        root,
        header,
        titleEl,
        sectionPill,
        bpmPill,
        pianoRoll,
        keyDisplay,
        circleOfFifths,
        colorKey,
        lastRender: null,
      };

      mounted = instance;

      const fontsLoaded = Promise.all(
        STUDIO_CONSOLE_FONT_LOADS.map(({ font, text }) => doc.fonts.load(font, text)),
      ).then(() => {
        // Text drawn on the canvas before the fonts arrived is drawn again.
        if (mounted === instance) renderLastFrame();
      });
      return Promise.all([fontsLoaded, pianoRoll.measured]).then(() => undefined);
    },

    updateSnapshot(snapshot: VisualSnapshot): void {
      if (!mounted) return;
      mounted.pianoRoll.updateSnapshot(snapshot);
    },

    render(snapshot: VisualSnapshot, timeSec: number, state: ViewState): void {
      if (!mounted) return;
      renderInto(mounted, snapshot, timeSec, state);
    },

    unmount,
  };
}
