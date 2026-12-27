// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { TrackId } from '../generated';
import { studioConsole } from '../themes/studio-console';
import { STUDIO_CONSOLE_STYLES } from '../themes/studio-console/styles';
import type { ColorMode, ViewState } from '../types';
import { buildFixture, type ReportedSize } from './fixture';

function createCanvasRecorder(): {
  ctx: CanvasRenderingContext2D;
  calls: string[];
} {
  const calls: string[] = [];
  const gradient = { addColorStop: () => undefined };
  const ctx = {
    fillStyle: '',
    strokeStyle: '',
    lineWidth: 1,
    globalAlpha: 1,
    font: '',
    save: () => calls.push('save'),
    restore: () => calls.push('restore'),
    scale: (x: number, y: number) => calls.push(`scale:${x},${y}`),
    translate: (x: number, y: number) => calls.push(`translate:${x.toFixed(1)},${y.toFixed(1)}`),
    rect: (x: number, y: number, w: number, h: number) =>
      calls.push(`rect:${x.toFixed(1)},${y.toFixed(1)},${w.toFixed(1)},${h.toFixed(1)}`),
    clip: () => calls.push('clip'),
    fillRect: (x: number, y: number, w: number, h: number) =>
      calls.push(`fillRect:${x.toFixed(1)},${y.toFixed(1)},${w.toFixed(1)},${h.toFixed(1)}`),
    beginPath: () => calls.push('beginPath'),
    closePath: () => calls.push('closePath'),
    moveTo: (x: number, y: number) => calls.push(`moveTo:${x.toFixed(1)},${y.toFixed(1)}`),
    lineTo: (x: number, y: number) => calls.push(`lineTo:${x.toFixed(1)},${y.toFixed(1)}`),
    quadraticCurveTo: () => calls.push('quad'),
    arc: (x: number, y: number, r: number) =>
      calls.push(`arc:${x.toFixed(1)},${y.toFixed(1)},${r.toFixed(1)}`),
    fill: () => calls.push(`fill:${String(ctx.fillStyle)}`),
    stroke: () => calls.push(`stroke:${String(ctx.strokeStyle)}`),
    fillText: (text: string) => calls.push(`text:${text}`),
    measureText: (text: string) => ({ width: text.length * 7 }),
    createLinearGradient: () => gradient,
    createRadialGradient: () => gradient,
  } as unknown as CanvasRenderingContext2D;
  return { ctx, calls };
}

function visibleCount(container: HTMLElement, role: string): number {
  return [...container.querySelectorAll(`[data-role="${role}"]`)].filter(
    (element) => element.getAttribute('visibility') === 'visible',
  ).length;
}

function textOf(container: HTMLElement, role: string): string | null {
  return container.querySelector(`[data-role="${role}"]`)?.textContent ?? null;
}

/** jsdom has no `document.fonts`, so the tests provide the part the theme uses. */
function stubFontLoading(load: (font: string, text?: string) => Promise<unknown>): void {
  Object.defineProperty(document, 'fonts', { configurable: true, value: { load } });
}

beforeEach(() => {
  stubFontLoading(() => Promise.resolve([]));
});

afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  Reflect.deleteProperty(document, 'fonts');
  document.body.innerHTML = '';
});

describe('studio-console theme', () => {
  it('keeps its stylesheet independent of Desktop theme variables', () => {
    expect(STUDIO_CONSOLE_STYLES).not.toContain('var(--');
  });

  it('bundles the fonts it draws with', () => {
    expect(STUDIO_CONSOLE_STYLES.match(/@font-face/g)).toHaveLength(3);
    for (const family of ['Riffra Inter', 'Riffra JetBrains Mono', 'Riffra Music']) {
      expect(STUDIO_CONSOLE_STYLES).toContain(`font-family: '${family}'`);
    }
  });

  it('resolves mount once the fonts are loaded and the timeline is measured', async () => {
    // Arrange
    const container = document.createElement('div');
    document.body.appendChild(container);
    const finishLoading: (() => void)[] = [];
    const load = vi.fn(
      () =>
        new Promise<void>((resolve) => {
          finishLoading.push(resolve);
        }),
    );
    stubFontLoading(load);
    let reportSize: ((sizes: ReportedSize[]) => void) | undefined;
    vi.stubGlobal(
      'ResizeObserver',
      class {
        observe = vi.fn();
        disconnect = vi.fn();
        constructor(callback: (sizes: ReportedSize[]) => void) {
          reportSize = callback;
        }
      },
    );
    const theme = studioConsole.create();
    const settled = vi.fn();

    // Act
    const mounted = theme.mount(container, buildFixture()).then(settled);
    reportSize?.([{ contentRect: { width: 800, height: 400 } }]);
    await Promise.resolve();
    const settledBeforeFonts = settled.mock.calls.length;
    finishLoading.forEach((finish) => finish());
    await mounted;

    // Assert
    expect(load.mock.calls).toEqual([
      ["600 13px 'Riffra Inter'", undefined],
      ["500 10px 'Riffra JetBrains Mono'", undefined],
      ["400 13px 'Riffra Music'", '♭♯'],
    ]);
    expect(settledBeforeFonts).toBe(0);
    expect(settled).toHaveBeenCalledTimes(1);

    theme.unmount();
  });

  it('ignores zero-sized ResizeObserver measurements until a positive size arrives', async () => {
    // Arrange
    const container = document.createElement('div');
    document.body.appendChild(container);
    let reportSize: ((sizes: ReportedSize[]) => void) | undefined;
    vi.stubGlobal(
      'ResizeObserver',
      class {
        observe = vi.fn();
        disconnect = vi.fn();
        constructor(callback: (sizes: ReportedSize[]) => void) {
          reportSize = callback;
        }
      },
    );
    const theme = studioConsole.create();
    const settled = vi.fn();

    // Act
    const mounted = theme.mount(container, buildFixture()).then(settled);
    reportSize?.([{ contentRect: { width: 0, height: 0 } }]);
    await Promise.resolve();
    await Promise.resolve();
    const settledAfterZero = settled.mock.calls.length;
    reportSize?.([{ contentRect: { width: 640, height: 360 } }]);
    await mounted;

    // Assert
    expect(settledAfterZero).toBe(0);
    expect(settled).toHaveBeenCalledOnce();

    theme.unmount();
  });

  it('resolves mount when it is unmounted before the timeline is ever measured', async () => {
    // Arrange
    const container = document.createElement('div');
    document.body.appendChild(container);
    vi.stubGlobal(
      'ResizeObserver',
      class {
        observe = vi.fn();
        disconnect = vi.fn();
      },
    );
    const theme = studioConsole.create();
    const settled = vi.fn();

    // Act
    const mounted = theme.mount(container, buildFixture()).then(settled);
    theme.unmount();
    await mounted;

    // Assert
    expect(settled).toHaveBeenCalledOnce();
  });

  it('draws each rhythm row at the hit time on the timeline axis', () => {
    // Arrange
    const container = document.createElement('div');
    document.body.appendChild(container);
    const snapshot = buildFixture({
      drumLanes: [
        {
          trackId: 'drums' as TrackId,
          pitch: 36,
          label: 'kick',
          hits: [{ t: 0, bar: 1, step: 0, velocity: 120, accent: true }],
        },
      ],
    });
    let reportSize: ((sizes: ReportedSize[]) => void) | undefined;
    vi.stubGlobal(
      'ResizeObserver',
      class {
        observe = vi.fn();
        disconnect = vi.fn();
        constructor(callback: (sizes: ReportedSize[]) => void) {
          reportSize = callback;
        }
      },
    );
    const recorder = createCanvasRecorder();
    vi.spyOn(HTMLCanvasElement.prototype, 'getContext').mockReturnValue(recorder.ctx);
    const theme = studioConsole.create();
    void theme.mount(container, snapshot);
    reportSize?.([{ contentRect: { width: 800, height: 400 } }]);

    // Act
    theme.render(snapshot, 0, { colorMode: 'harmony' });

    // Assert: the hit block starts on the playhead (64px gutter + 28% of 736px = 270.1px)
    expect(recorder.calls).toContain('text:KICK');
    const blockStarts = recorder.calls
      .filter((call) => call.startsWith('moveTo:'))
      .map((call) => Number(call.slice('moveTo:'.length).split(',')[0]));
    expect(blockStarts.some((x) => x >= 270 && x <= 274)).toBe(true);

    theme.unmount();
  });

  it('mounts, renders across timestamps and color modes without recreating DOM, and cleans up on unmount', () => {
    // Arrange
    const container = document.createElement('div');
    document.body.appendChild(container);
    const snapshot = buildFixture();
    const theme = studioConsole.create();

    const observeSpy = vi.fn();
    const disconnectSpy = vi.fn();
    let reportSize: ((sizes: ReportedSize[]) => void) | undefined;
    vi.stubGlobal(
      'ResizeObserver',
      class {
        observe = observeSpy;
        disconnect = disconnectSpy;
        constructor(callback: (sizes: ReportedSize[]) => void) {
          reportSize = callback;
        }
      },
    );

    const recorder = createCanvasRecorder();
    vi.spyOn(HTMLCanvasElement.prototype, 'getContext').mockReturnValue(recorder.ctx);

    // Act
    void theme.mount(container, snapshot);
    reportSize?.([{ contentRect: { width: 800, height: 300 } }]);
    const rootBefore = container.querySelector('.sc-root');
    const wedgeBefore = container.querySelector('[data-role="circle-of-fifths"] path');

    theme.render(snapshot, 2.5, { colorMode: 'harmony', layout: '16:9' });

    // Assert: the chord lane labels the degree and the symbol, and the circle
    // joins the five chord tones into one shape marked at its root
    expect(recorder.calls).toContain('text:♭VImaj7(♯11)');
    expect(recorder.calls).toContain('text:B♭maj7(♯11)');
    expect(visibleCount(container, 'chord-node')).toBe(5);
    expect(visibleCount(container, 'chord-root')).toBe(1);
    expect(textOf(container, 'circle-chord-primary')).toBe('♭VImaj7(♯11)');
    expect(textOf(container, 'circle-chord-secondary')).toBe('B♭maj7(♯11)');
    expect(textOf(container, 'key-tonic')).toBe('D');
    expect(textOf(container, 'key-scale')).toBe('Minor');

    // Act: advance across modulation and switch through all 3 color modes
    const modes: ColorMode[] = ['harmony', 'velocity', 'track'];
    for (const mode of modes) {
      theme.render(snapshot, 4.2, { colorMode: mode, layout: '9:16' });
    }

    // Assert: same DOM nodes reused, chord without degree is labeled by its symbol
    expect(container.querySelector('.sc-root')).toBe(rootBefore);
    expect(container.querySelector('[data-role="circle-of-fifths"] path')).toBe(wedgeBefore);
    expect(container.querySelector('.sc-root')?.getAttribute('data-arrangement')).toBe('vertical');
    expect(recorder.calls).toContain('text:Fmaj7');
    expect(textOf(container, 'circle-chord-primary')).toBe('Fmaj7');
    expect(textOf(container, 'circle-chord-secondary')).toBe('');
    expect(textOf(container, 'key-tonic')).toBe('F');

    // Act & Assert: unmount releases observer and removes DOM
    theme.unmount();
    expect(disconnectSpy).toHaveBeenCalledTimes(observeSpy.mock.calls.length);
    expect(container.children).toHaveLength(0);
  });

  it('draws the canvas at the reported size in screen pixels, including CSS zoom', () => {
    // Arrange
    const container = document.createElement('div');
    document.body.appendChild(container);
    const snapshot = buildFixture();
    const theme = studioConsole.create();
    const callbacks: ((sizes: ReportedSize[]) => void)[] = [];
    vi.stubGlobal(
      'ResizeObserver',
      class {
        observe = vi.fn();
        disconnect = vi.fn();
        constructor(callback: (sizes: ReportedSize[]) => void) {
          callbacks.push(callback);
        }
      },
    );
    vi.spyOn(HTMLCanvasElement.prototype, 'getContext').mockReturnValue(createCanvasRecorder().ctx);
    void theme.mount(container, snapshot);
    const canvas = container.querySelector('canvas') as HTMLCanvasElement;
    Object.defineProperty(canvas, 'currentCSSZoom', { value: 1.5 });
    theme.render(snapshot, 0, { colorMode: 'harmony', layout: '9:16' });

    // Act
    for (const report of callbacks) report([{ contentRect: { width: 320, height: 200 } }]);

    // Assert
    const scale = Math.max(1, window.devicePixelRatio || 1) * 1.5;
    expect(canvas.width).toBe(Math.round(320 * scale));
    expect(canvas.height).toBe(Math.round(200 * scale));

    theme.unmount();
  });

  it('handles missing key and empty chords gracefully', () => {
    // Arrange
    vi.spyOn(HTMLCanvasElement.prototype, 'getContext').mockReturnValue(null);
    const container = document.createElement('div');
    document.body.appendChild(container);
    const snapshot = buildFixture({
      sections: [{ name: 'Unkeyed', occurrence: 1, startSec: 0, endSec: 12 }],
      chords: [],
    });
    const theme = studioConsole.create();

    // Act
    void theme.mount(container, snapshot);
    theme.render(snapshot, 1.0, { colorMode: 'harmony' });

    // Assert
    expect(visibleCount(container, 'chord-shape')).toBe(0);
    expect(visibleCount(container, 'circle-tonic')).toBe(0);
    expect((container.querySelector('[data-role="key"]') as HTMLElement).hidden).toBe(true);
    expect(textOf(container, 'circle-chord-primary')).toBe('');

    theme.unmount();
  });

  it('switches the color mode from the color key only when the host allows it', () => {
    // Arrange
    vi.spyOn(HTMLCanvasElement.prototype, 'getContext').mockReturnValue(null);
    const container = document.createElement('div');
    document.body.appendChild(container);
    const snapshot = buildFixture();
    const theme = studioConsole.create();
    const onColorModeChange = vi.fn();
    void theme.mount(container, snapshot);
    const select = container.querySelector('select') as HTMLSelectElement;

    // Act
    theme.render(snapshot, 0, { colorMode: 'track' });
    const hiddenWithoutHost = select.hidden;
    theme.render(snapshot, 0, { colorMode: 'track', onColorModeChange });
    select.value = 'velocity';
    select.dispatchEvent(new Event('change'));

    // Assert
    expect(hiddenWithoutHost).toBe(true);
    expect(select.hidden).toBe(false);
    expect(onColorModeChange).toHaveBeenCalledWith('velocity');
    expect(container.querySelector('.sc-legend-item span:last-child')?.textContent).toBe(
      'Grand Piano',
    );

    theme.unmount();
  });

  it('maps piano-roll clicks to clamped seek times and detaches listeners on unmount', () => {
    // Arrange
    vi.spyOn(HTMLCanvasElement.prototype, 'getContext').mockReturnValue(null);
    const container = document.createElement('div');
    document.body.appendChild(container);
    const snapshot = buildFixture({ durationSec: 10 });
    const theme = studioConsole.create();
    const onSeek = vi.fn();

    void theme.mount(container, snapshot);
    theme.render(snapshot, 2.0, { colorMode: 'harmony', onSeek });

    const canvas = container.querySelector('canvas') as HTMLCanvasElement;
    vi.spyOn(canvas, 'getBoundingClientRect').mockReturnValue({
      left: 100,
      top: 0,
      width: 400,
      height: 200,
      right: 500,
      bottom: 200,
      x: 100,
      y: 0,
      toJSON: () => ({}),
    });

    // Act: click at playhead ratio (64px gutter + 28% of 336 = 158.08px from left -> 2.0s) and past right edge (clamped to durationSec)
    canvas.dispatchEvent(new MouseEvent('click', { clientX: 258.08, bubbles: true }));
    canvas.dispatchEvent(new MouseEvent('click', { clientX: 1000, bubbles: true }));
    canvas.dispatchEvent(new MouseEvent('click', { clientX: 0, bubbles: true }));

    // Assert
    expect(onSeek).toHaveBeenCalledTimes(3);
    expect(onSeek.mock.calls[0][0]).toBeCloseTo(2.0, 2);
    expect(onSeek.mock.calls[1][0]).toBe(10);
    expect(onSeek.mock.calls[2][0]).toBe(0);

    // Unmount detaches listener
    theme.unmount();
    canvas.dispatchEvent(new MouseEvent('click', { clientX: 212, bubbles: true }));
    expect(onSeek).toHaveBeenCalledTimes(3);
  });

  it('produces identical DOM and canvas output for the same inputs regardless of prior render history', () => {
    // Arrange
    const snapshot = buildFixture();
    const state: ViewState = { colorMode: 'harmony', layout: '16:9' };

    const containerA = document.createElement('div');
    const containerB = document.createElement('div');
    document.body.append(containerA, containerB);

    const recorderA = createCanvasRecorder();
    const recorderB = createCanvasRecorder();

    const themeA = studioConsole.create();
    const themeB = studioConsole.create();

    void themeA.mount(containerA, snapshot);
    void themeB.mount(containerB, snapshot);

    const canvasA = containerA.querySelector('canvas') as HTMLCanvasElement;
    const canvasB = containerB.querySelector('canvas') as HTMLCanvasElement;
    vi.spyOn(canvasA, 'getContext').mockReturnValue(recorderA.ctx);
    vi.spyOn(canvasB, 'getContext').mockReturnValue(recorderB.ctx);

    // Act: themeA jumps directly to 4.2s; themeB renders 0s -> 8s -> 4.2s
    themeA.render(snapshot, 4.2, state);

    themeB.render(snapshot, 0, state);
    themeB.render(snapshot, 8.0, state);
    recorderB.calls.length = 0;
    themeB.render(snapshot, 4.2, state);

    // Assert
    expect(containerB.innerHTML).toBe(containerA.innerHTML);
    expect(recorderB.calls).toEqual(recorderA.calls);

    themeA.unmount();
    themeB.unmount();
  });
});
