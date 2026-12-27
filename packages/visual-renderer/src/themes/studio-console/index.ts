import type { VisualSnapshot } from '../../generated';
import type { ViewState, VisualTheme, VisualThemeEntry } from '../../types';
import { chooseArrangement, type ContainerSize } from './arrangement';
import { CircleOfFifthsView } from './circle-of-fifths';
import { ColorKeyView } from './color-key';
import { STUDIO_CONSOLE_FONT_LOADS } from './fonts';
import { KeyDisplayView } from './key-display';
import { PianoRollView } from './piano-roll';
import { STUDIO_CONSOLE_STYLES } from './styles';

interface MountedInstance {
  styleEl: HTMLStyleElement;
  root: HTMLDivElement;
  containerSize: ContainerSize | null;
  resizeObserver: ResizeObserver | null;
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

export const studioConsole: VisualThemeEntry = {
  id: 'studio-console',
  name: 'Studio Console',
  description:
    'Dark studio visualizer with one scrolling timeline of chords, notes, sustain, and rhythm beside a Circle of Fifths.',
  create(): VisualTheme {
    let mounted: MountedInstance | null = null;

    const renderInto = (
      instance: MountedInstance,
      snapshot: VisualSnapshot,
      timeSec: number,
      state: ViewState,
    ): void => {
      const arrangement = chooseArrangement(state.layout ?? 'free', instance.containerSize);
      if (instance.root.dataset.arrangement !== arrangement)
        instance.root.dataset.arrangement = arrangement;

      instance.pianoRoll.render(snapshot, timeSec, state, arrangement);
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
      mounted.resizeObserver?.disconnect();
      mounted.pianoRoll.unmount();
      mounted.colorKey.unmount();
      mounted.root.remove();
      mounted.styleEl.remove();
      mounted = null;
    };

    return {
      mount(container: HTMLElement, snapshot: VisualSnapshot): Promise<void> {
        if (mounted) unmount();

        const doc = container.ownerDocument;
        const styleEl = doc.createElement('style');
        styleEl.setAttribute('data-theme', 'studio-console');
        styleEl.textContent = STUDIO_CONSOLE_STYLES;

        const root = doc.createElement('div');
        root.className = 'sc-root';
        root.dataset.theme = 'studio-console';
        const containerSize = positiveSize(container.clientWidth, container.clientHeight);
        root.dataset.arrangement = chooseArrangement('free', containerSize);

        const resizeObserver =
          typeof ResizeObserver === 'undefined'
            ? null
            : new ResizeObserver(([entry]) => {
                if (!mounted || !entry) return;
                const { width, height } = entry.contentRect;
                mounted.containerSize = positiveSize(width, height) ?? mounted.containerSize;
                renderLastFrame();
              });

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
        frame.append(main);
        root.append(frame);
        container.append(styleEl, root);

        const instance: MountedInstance = {
          styleEl,
          root,
          containerSize,
          resizeObserver,
          pianoRoll,
          keyDisplay,
          circleOfFifths,
          colorKey,
          lastRender: null,
        };

        mounted = instance;
        resizeObserver?.observe(container);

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
  },
};

function positiveSize(width: number, height: number): ContainerSize | null {
  return width > 0 && height > 0 ? { width, height } : null;
}
