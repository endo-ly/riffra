// @vitest-environment jsdom
import '@testing-library/jest-dom/vitest';
import { act, cleanup } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { VisualSnapshot } from '@riffra/visual-renderer';
import { ShowcaseStage } from '@/features/showcase/ShowcaseStage';
import { createFakeNativeApi } from '@/test/support/fake-native-api';
import { renderWithSession } from '@/test/support/session-provider';

interface FakeThemeEntry {
  readonly id: string;
  readonly name: string;
  readonly description: string;
  create(): unknown;
}

const themeRegistry = vi.hoisted(() => ({
  entries: new Map<string, FakeThemeEntry>(),
  defaultId: 'alpha',
}));

vi.mock('@riffra/visual-renderer', () => ({
  visualThemeEntry: (id: string | null) =>
    themeRegistry.entries.get(id ?? '') ?? themeRegistry.entries.get(themeRegistry.defaultId),
}));

function createFakeTheme(id: string) {
  const state = {
    mounts: 0,
    unmounts: 0,
    renders: 0,
    resolveMount: null as (() => void) | null,
  };
  const entry: FakeThemeEntry = {
    id,
    name: id,
    description: '',
    create: () => ({
      mount: () => {
        state.mounts += 1;
        return new Promise<void>((resolve) => {
          state.resolveMount = resolve;
        });
      },
      render: () => {
        state.renders += 1;
      },
      unmount: () => {
        state.unmounts += 1;
      },
    }),
  };
  return { entry, state };
}

beforeEach(() => {
  themeRegistry.entries.clear();
  themeRegistry.defaultId = 'alpha';
  vi.stubGlobal(
    'ResizeObserver',
    class {
      observe = vi.fn();
      disconnect = vi.fn();
    },
  );
});

afterEach(() => {
  cleanup();
  localStorage.clear();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe('ShowcaseStage', () => {
  it('unmounts the old theme and ignores its late mount when another theme is selected', async () => {
    // Arrange
    const alpha = createFakeTheme('alpha');
    const beta = createFakeTheme('beta');
    themeRegistry.entries.set('alpha', alpha.entry);
    themeRegistry.entries.set('beta', beta.entry);
    const { session } = renderWithSession(
      <ShowcaseStage
        snapshot={{} as VisualSnapshot}
        colorMode="harmony"
        onColorModeChange={() => undefined}
        frame="free"
        allowColorModeChange={false}
      />,
      { api: createFakeNativeApi() },
    );
    expect(alpha.state.mounts).toBe(1);
    expect(beta.state.mounts).toBe(0);

    // Act
    act(() => session.actions.workspace.setShowcaseThemeId('beta'));

    // Assert
    expect(alpha.state.unmounts).toBe(1);
    expect(beta.state.mounts).toBe(1);
    const rendersAfterSwitch = { alpha: alpha.state.renders, beta: beta.state.renders };

    // Act
    await act(async () => alpha.state.resolveMount?.());

    // Assert
    expect(alpha.state.renders).toBe(rendersAfterSwitch.alpha);
    expect(beta.state.renders).toBe(rendersAfterSwitch.beta);
  });
});
