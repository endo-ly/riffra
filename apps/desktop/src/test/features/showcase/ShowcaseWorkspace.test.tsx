// @vitest-environment jsdom

import '@testing-library/jest-dom/vitest';
import { cleanup, fireEvent, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { VisualSnapshot } from '@riffra/visual-renderer';
import type * as Dialog from '@/native/dialog';
import { saveVisualExportFolder } from '@/native/dialog';
import { createFakeNativeApi, type FakeNativeApi } from '@/test/support/fake-native-api';
import { renderDesktopApp } from '@/test/support/desktop-app';

vi.mock('@/native/dialog', async (importOriginal) => ({
  ...(await importOriginal<typeof Dialog>()),
  saveVisualExportFolder: vi.fn(),
}));

beforeEach(() => {
  Object.defineProperty(document, 'fonts', {
    configurable: true,
    value: { load: () => Promise.resolve([]) },
  });
  vi.stubGlobal(
    'ResizeObserver',
    class {
      observe = vi.fn();
      disconnect = vi.fn();
    },
  );
  vi.spyOn(HTMLCanvasElement.prototype, 'getContext').mockReturnValue(null);
});

afterEach(() => {
  Reflect.deleteProperty(document, 'fonts');
  cleanup();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

function renderApp(api: FakeNativeApi) {
  renderDesktopApp(api);
}

async function waitForShell() {
  await waitFor(() => expect(screen.getByRole('main')).toBeInTheDocument());
}

function viewModeButton(label: 'Edit' | 'Showcase') {
  return screen.getByRole('button', { name: label });
}

function snapshotCalls(api: FakeNativeApi) {
  return api.calls.filter((call) => call === 'getVisualSnapshot').length;
}

function visualSnapshot(): VisualSnapshot {
  return {
    schemaVersion: 1,
    title: 'Showcase Test',
    durationSec: 8,
    tempos: [{ t: 0, bpm: 120 }],
    meters: [{ t: 0, bar: 1, numerator: 4, denominator: 4 }],
    beats: [
      { t: 0, bar: 1, beat: 1, downbeat: true },
      { t: 0.5, bar: 1, beat: 2, downbeat: false },
    ],
    sections: [],
    chords: [],
    tracks: [],
    drumLanes: [],
  };
}

describe('Showcase integration', () => {
  it('switches between Edit and Showcase from the global bar and with V', async () => {
    // Arrange
    const api = createFakeNativeApi();
    const user = userEvent.setup();
    renderApp(api);
    await waitForShell();
    expect(viewModeButton('Edit')).toHaveAttribute('aria-pressed', 'true');
    expect(document.querySelector('[data-arrange-workspace]')).toBeInTheDocument();

    // Act
    await user.click(viewModeButton('Showcase'));

    // Assert
    await waitFor(() => expect(viewModeButton('Showcase')).toHaveAttribute('aria-pressed', 'true'));
    expect(document.querySelector('[data-showcase-workspace]')).toBeInTheDocument();
    expect(document.querySelector('[data-arrange-workspace]')).not.toBeInTheDocument();

    // Act
    await user.keyboard('v');

    // Assert
    await waitFor(() => expect(viewModeButton('Edit')).toHaveAttribute('aria-pressed', 'true'));
    expect(document.querySelector('[data-arrange-workspace]')).toBeInTheDocument();
  });

  it('leaves the view mode to Ctrl+V, typing targets, and handled key events', async () => {
    // Arrange
    const api = createFakeNativeApi();
    const user = userEvent.setup();
    renderApp(api);
    await waitForShell();

    // Act: modified keys belong to the browser or the operating system.
    fireEvent.keyDown(document.body, { key: 'v', code: 'KeyV', ctrlKey: true });

    // Assert
    expect(viewModeButton('Edit')).toHaveAttribute('aria-pressed', 'true');

    // Act: typing into the command palette must not switch views.
    await user.keyboard('{Control>}k{/Control}');
    await user.keyboard('v');

    // Assert
    expect(viewModeButton('Edit')).toHaveAttribute('aria-pressed', 'true');

    // Act: a consumed key event stays consumed.
    await user.keyboard('{Escape}');
    const consume = (event: KeyboardEvent) => event.preventDefault();
    window.addEventListener('keydown', consume, true);
    fireEvent.keyDown(document.body, { key: 'v', code: 'KeyV' });
    window.removeEventListener('keydown', consume, true);

    // Assert
    expect(viewModeButton('Edit')).toHaveAttribute('aria-pressed', 'true');
  });

  it('leaves Space to a focused control in Showcase mode', async () => {
    // Arrange
    const api = createFakeNativeApi();
    const user = userEvent.setup();
    renderApp(api);
    await waitForShell();
    await user.click(viewModeButton('Showcase'));
    await waitFor(() =>
      expect(document.querySelector('[data-showcase-workspace]')).toBeInTheDocument(),
    );
    const playbackCalls = () => api.calls.filter((call) => call === 'playTimeline').length;
    viewModeButton('Edit').focus();

    // Act
    await user.keyboard(' ');

    // Assert
    await waitFor(() =>
      expect(document.querySelector('[data-arrange-workspace]')).toBeInTheDocument(),
    );
    expect(playbackCalls()).toBe(0);
  });

  it('toggles playback with Space in Showcase mode', async () => {
    // Arrange
    const api = createFakeNativeApi();
    const user = userEvent.setup();
    renderApp(api);
    await waitForShell();
    fireEvent.keyDown(document.body, { key: 'v', code: 'KeyV' });
    await waitFor(() =>
      expect(document.querySelector('[data-showcase-workspace]')).toBeInTheDocument(),
    );
    const calls = () => api.calls.filter((call) => call === 'playTimeline').length;
    expect(calls()).toBe(0);

    // Act
    await user.keyboard(' ');

    // Assert
    await waitFor(() => expect(calls()).toBe(1));
  });

  it('reads the snapshot only while Showcase is shown and renders the theme', async () => {
    // Arrange
    const snapshot = visualSnapshot();
    const api = createFakeNativeApi({ responses: { getVisualSnapshot: () => snapshot } });
    renderApp(api);
    await waitForShell();
    expect(snapshotCalls(api)).toBe(0);

    // Act
    fireEvent.keyDown(document.body, { key: 'v', code: 'KeyV' });

    // Assert
    await waitFor(() => expect(snapshotCalls(api)).toBe(1));
    await waitFor(() =>
      expect(document.querySelector('[data-showcase-workspace] [data-theme]')).toBeInTheDocument(),
    );

    // Act
    fireEvent.keyDown(document.body, { key: 'v', code: 'KeyV' });

    // Assert
    await waitFor(() =>
      expect(document.querySelector('[data-showcase-workspace]')).not.toBeInTheDocument(),
    );
    expect(snapshotCalls(api)).toBe(1);
    expect(
      document.querySelector('[data-showcase-workspace] [data-theme]'),
    ).not.toBeInTheDocument();
  });

  it('keeps the previous snapshot while a newer one is loading', async () => {
    // Arrange
    const first = visualSnapshot();
    let resolveSecond!: (snapshot: VisualSnapshot | null) => void;
    let calls = 0;
    const api = createFakeNativeApi({
      responses: {
        getVisualSnapshot: () => {
          calls += 1;
          return calls === 1
            ? first
            : new Promise<VisualSnapshot | null>((resolve) => {
                resolveSecond = resolve;
              });
        },
      },
    });
    renderApp(api);
    await waitForShell();
    fireEvent.keyDown(document.body, { key: 'v', code: 'KeyV' });
    await waitFor(() =>
      expect(document.querySelector('[data-showcase-workspace] [data-theme]')).toBeInTheDocument(),
    );

    // Act
    api.emitCanonicalStateChanged({
      ...api.bootstrapState.canonical,
      sequence: api.bootstrapState.canonical.sequence + 1,
    });

    // Assert: the previous snapshot stays visible while the newer one loads.
    await waitFor(() => expect(calls).toBe(2));
    expect(document.querySelector('[data-showcase-workspace] [data-theme]')).toBeInTheDocument();
    expect(screen.queryByText('Preparing Showcase…')).not.toBeInTheDocument();
    resolveSecond(first);
    await waitFor(() =>
      expect(document.querySelector('[data-showcase-workspace] [data-theme]')).toBeInTheDocument(),
    );
  });

  it('keeps the view mode switch available while a Project is switching', async () => {
    // Arrange
    const activeProjectId = '01900000-0000-7000-8000-000000000001';
    const otherProjectId = '01900000-0000-7000-8000-000000000002';
    const api = createFakeNativeApi({
      bootstrapState: {
        projectState: {
          activeProjectId,
          projects: [
            { projectId: activeProjectId, name: 'Untitled Project', updatedAtMs: 2, error: null },
            { projectId: otherProjectId, name: 'Other Project', updatedAtMs: 1, error: null },
          ],
        },
      },
    });
    api.setResponse('openProject', () => new Promise(() => undefined));
    const user = userEvent.setup();
    renderApp(api);
    await waitForShell();
    await user.click(viewModeButton('Showcase'));
    await waitFor(() =>
      expect(document.querySelector('[data-showcase-workspace]')).toBeInTheDocument(),
    );

    // Act
    await user.click(screen.getByRole('button', { name: /Project: Untitled Project/ }));
    await user.click(screen.getByRole('button', { name: /Other Project/ }));

    // Assert
    const edit = viewModeButton('Edit');
    await waitFor(() => expect(edit).toBeEnabled());
    fireEvent.click(edit);
    expect(document.querySelector('[data-arrange-workspace]')).toBeInTheDocument();
  });

  it('shows the empty state when the Project has nothing to visualize', async () => {
    // Arrange
    const api = createFakeNativeApi();
    renderApp(api);
    await waitForShell();

    // Act
    fireEvent.keyDown(document.body, { key: 'v', code: 'KeyV' });

    // Assert
    await waitFor(() => expect(snapshotCalls(api)).toBe(1));
    expect(await screen.findByText('Nothing to visualize yet')).toBeInTheDocument();
    expect(
      document.querySelector('[data-showcase-workspace] [data-theme]'),
    ).not.toBeInTheDocument();
  });

  it('replaces the history buttons with the frame, clean display, and export controls', async () => {
    // Arrange
    const api = createFakeNativeApi();
    const user = userEvent.setup();
    renderApp(api);
    await waitForShell();
    expect(screen.getByRole('button', { name: 'Undo' })).toBeInTheDocument();

    // Act
    await user.click(viewModeButton('Showcase'));

    // Assert
    const frames = await screen.findByRole('group', { name: 'Frame' });
    expect(
      within(frames)
        .getAllByRole('button')
        .map((button) => button.ariaLabel),
    ).toEqual(['Fit', '16:9', '9:16']);
    expect(within(frames).getByRole('button', { name: 'Fit' })).toHaveAttribute(
      'aria-pressed',
      'true',
    );
    expect(screen.getByRole('button', { name: 'Clean display' })).toBeInTheDocument();
    await waitFor(() =>
      expect(screen.getByRole('button', { name: 'Export for Video' })).toBeEnabled(),
    );
    expect(screen.queryByRole('button', { name: 'Undo' })).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Redo' })).not.toBeInTheDocument();
  });

  it('leaves clean display by the exit button, H on the physical key, and V', async () => {
    // Arrange
    const api = createFakeNativeApi();
    const user = userEvent.setup();
    renderApp(api);
    await waitForShell();
    await user.click(viewModeButton('Showcase'));
    const controlBar = () => document.querySelector('[data-global-control-bar]');
    const exitButton = () => screen.queryByRole('button', { name: 'Exit clean display' });
    await waitFor(() => expect(controlBar()).toBeInTheDocument());

    // Act
    await user.click(screen.getByRole('button', { name: 'Clean display' }));

    // Assert: only the Showcase remains, and the exit button waits for the pointer.
    expect(controlBar()).not.toBeInTheDocument();
    expect(document.querySelector('[data-showcase-workspace]')).toBeInTheDocument();
    expect(exitButton()).not.toBeInTheDocument();

    // Act
    fireEvent.pointerMove(document.querySelector('[data-showcase-workspace]')!);
    await user.click(screen.getByRole('button', { name: 'Exit clean display' }));

    // Assert
    expect(controlBar()).toBeInTheDocument();

    // Act: H follows the physical key, so it works while an IME reports `Process`.
    fireEvent.keyDown(window, { key: 'Process', code: 'KeyH' });

    // Assert
    expect(controlBar()).not.toBeInTheDocument();

    // Act: V leaves clean display on its way back to Edit.
    await user.keyboard('v');
    await user.keyboard('v');

    // Assert
    expect(document.querySelector('[data-showcase-workspace]')).toBeInTheDocument();
    expect(controlBar()).toBeInTheDocument();
  });

  it('lays the theme out for the chosen frame and offers the color select only in the fit view', async () => {
    // Arrange
    const api = createFakeNativeApi({ responses: { getVisualSnapshot: () => visualSnapshot() } });
    const user = userEvent.setup();
    renderApp(api);
    await waitForShell();
    await user.click(viewModeButton('Showcase'));
    const root = async () => {
      const element = await screen.findByText('', { selector: '.sc-root' });
      return {
        arrangement: element.dataset.arrangement,
        colorSelectHidden: element.querySelector<HTMLElement>('.sc-color-mode')?.hidden,
      };
    };
    await waitFor(async () =>
      expect(await root()).toEqual({ arrangement: 'wide', colorSelectHidden: false }),
    );

    // Act
    await user.click(screen.getByRole('button', { name: '9:16' }));

    // Assert
    await waitFor(async () =>
      expect(await root()).toEqual({ arrangement: 'vertical', colorSelectHidden: true }),
    );

    // Act
    await user.click(screen.getByRole('button', { name: 'Fit' }));
    await user.click(screen.getByRole('button', { name: 'Clean display' }));

    // Assert
    await waitFor(async () =>
      expect(await root()).toEqual({ arrangement: 'wide', colorSelectHidden: true }),
    );
  });

  it('exports the visual folder, then renders master.wav into it', async () => {
    // Arrange
    vi.mocked(saveVisualExportFolder).mockResolvedValue('C:\\exports\\song-visual');
    const api = createFakeNativeApi();
    const exportVisual = vi.spyOn(api, 'exportVisual');
    const startRenderJob = vi.fn(async () => ({
      kind: 'render' as const,
      id: 'render-job',
      state: 'completed' as const,
      message: 'done',
      result: {},
    }));
    api.startRenderJob = startRenderJob as unknown as FakeNativeApi['startRenderJob'];
    const user = userEvent.setup();
    renderApp(api);
    await waitForShell();
    await user.click(viewModeButton('Showcase'));

    // Act
    const exportButton = await screen.findByRole('button', { name: 'Export for Video' });
    await waitFor(() => expect(exportButton).toBeEnabled());
    await user.click(exportButton);

    // Assert
    expect(await screen.findByText('Exported for video')).toBeInTheDocument();
    expect(exportVisual).toHaveBeenCalledWith('C:\\exports\\song-visual');
    expect(startRenderJob).toHaveBeenCalledWith({
      range: { kind: 'entireArrangement' },
      trackId: null,
      normalize: false,
      outputPath: 'C:\\exports\\song-visual\\master.wav',
    });
    expect(exportVisual.mock.invocationCallOrder[0]).toBeLessThan(
      startRenderJob.mock.invocationCallOrder[0]!,
    );
  });
});
