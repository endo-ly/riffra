// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { VISUAL_THEMES, visualThemeEntry } from '../themes';
import type { VisualLayout } from '../types';
import { buildFixture, type ReportedSize } from './fixture';

const LAYOUT_SIZES: readonly { layout: VisualLayout; width: number; height: number }[] = [
  { layout: '16:9', width: 800, height: 450 },
  { layout: '9:16', width: 450, height: 800 },
  { layout: 'free', width: 640, height: 480 },
];

beforeEach(() => {
  Object.defineProperty(document, 'fonts', {
    configurable: true,
    value: { load: () => Promise.resolve([]) },
  });
  vi.spyOn(HTMLCanvasElement.prototype, 'getContext').mockReturnValue(null);
});

afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  Reflect.deleteProperty(document, 'fonts');
  document.body.innerHTML = '';
});

describe('visual themes', () => {
  it('mounts, renders, and unmounts every theme in every layout without leaving state behind', async () => {
    // Arrange
    const snapshot = buildFixture();
    const resizeCallbacks: ((sizes: ReportedSize[]) => void)[] = [];
    const activeObservers = new Set<unknown>();
    vi.stubGlobal(
      'ResizeObserver',
      class {
        observe = vi.fn();
        disconnect = vi.fn(() => {
          activeObservers.delete(this);
        });
        constructor(callback: (sizes: ReportedSize[]) => void) {
          resizeCallbacks.push(callback);
          activeObservers.add(this);
        }
      },
    );
    const pendingFrames = new Set<number>();
    let nextFrame = 1;
    vi.stubGlobal('requestAnimationFrame', () => {
      const id = nextFrame;
      nextFrame += 1;
      pendingFrames.add(id);
      return id;
    });
    vi.stubGlobal('cancelAnimationFrame', (id: number) => {
      pendingFrames.delete(id);
    });

    const headChildren = document.head.childElementCount;

    for (const entry of VISUAL_THEMES) {
      for (const { layout, width, height } of LAYOUT_SIZES) {
        const container = document.createElement('div');
        document.body.appendChild(container);
        resizeCallbacks.length = 0;
        const shared = [window, document, container];
        const added = shared.map((target) => vi.spyOn(target, 'addEventListener'));
        const removed = shared.map((target) => vi.spyOn(target, 'removeEventListener'));
        const theme = entry.create();

        // Act
        const mounted = theme.mount(container, snapshot);
        for (const callback of resizeCallbacks) callback([{ contentRect: { width, height } }]);
        await mounted;
        theme.render(snapshot, 1, {
          colorMode: 'harmony',
          layout,
          onSeek: vi.fn(),
          onColorModeChange: vi.fn(),
        });
        const drawnElements = container.childElementCount;
        theme.unmount();

        // Assert
        expect(drawnElements).toBeGreaterThan(0);
        expect(container.childElementCount).toBe(0);
        expect(removed.map((spy) => spy.mock.calls.length)).toEqual(
          added.map((spy) => spy.mock.calls.length),
        );
        expect(pendingFrames.size).toBe(0);
        expect(activeObservers.size).toBe(0);
        expect(document.head.childElementCount).toBe(headChildren);
        container.remove();
        for (const spy of [...added, ...removed]) spy.mockRestore();
      }
    }
  });

  it('resolves a missing or unknown theme id to the first theme', () => {
    expect(visualThemeEntry(null)).toBe(VISUAL_THEMES[0]);
    expect(visualThemeEntry('unknown-theme')).toBe(VISUAL_THEMES[0]);
  });
});
