// @vitest-environment jsdom

import '@testing-library/jest-dom/vitest';
import { cleanup, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { createFakeNativeApi, type FakeNativeApi } from '@/test/support/fake-native-api';
import { renderDesktopApp } from '@/test/support/desktop-app';
import { canonicalState, defaultHistory, defaultSession } from '@/native/preview/fixtures';
import type { CreativeSession, ProjectState } from '@/model/generated';

beforeEach(() => {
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
  vi.unstubAllGlobals();
});

function renderApp(fake: FakeNativeApi) {
  return renderDesktopApp(fake);
}

function mutationResult(session: CreativeSession, sequence: number) {
  return {
    canonical: {
      projectId: '01900000-0000-7000-8000-000000000001',
      session,
      sequence,
      history: defaultHistory(),
    },
    projection: { state: 'notRequired' as const },
  };
}

async function waitForAppShell() {
  await waitFor(() => expect(screen.getByRole('main')).toBeInTheDocument());
}

describe('Undo/Redo (PRJ-003)', () => {
  it('undoes and redoes a session rename through the global bar', async () => {
    const original = defaultSession();
    const renamed = { ...original, projectName: 'My Project' };
    const activeProjectId = '01900000-0000-7000-8000-000000000001';
    const projectState = (name: string): ProjectState => ({
      activeProjectId,
      projects: [{ projectId: activeProjectId, name, updatedAtMs: 1, error: null }],
    });
    const fake = createFakeNativeApi({
      bootstrapState: {
        canonical: canonicalState(original),
        projectState: projectState('Untitled Project'),
      },
      responses: {
        renameProject: () => {
          fake.emitCanonicalStateChanged({
            ...canonicalState(renamed),
            sequence: 1,
            history: defaultHistory({ canUndo: true }),
          });
          fake.emitProjectStateChanged(projectState('My Project'));
          return projectState('My Project');
        },
        undoSession: () => {
          fake.emitCanonicalStateChanged({
            ...canonicalState(original),
            sequence: 2,
            history: defaultHistory({ canRedo: true }),
          });
          fake.emitProjectStateChanged(projectState('Untitled Project'));
          return mutationResult(original, 2);
        },
        redoSession: () => {
          fake.emitCanonicalStateChanged({
            ...canonicalState(renamed),
            sequence: 3,
            history: defaultHistory({ canUndo: true }),
          });
          fake.emitProjectStateChanged(projectState('My Project'));
          return mutationResult(renamed, 3);
        },
      },
    });
    renderApp(fake);
    await waitForAppShell();

    const user = userEvent.setup();
    await user.click(screen.getByRole('button', { name: /Project: Untitled Project/ }));
    const nameInput = await screen.findByRole('textbox', { name: 'Project name' });
    await user.clear(nameInput);
    await user.type(nameInput, 'My Project');
    await user.keyboard('{Enter}');

    await waitFor(() =>
      expect(screen.getByRole('button', { name: /Project: My Project/ })).toBeInTheDocument(),
    );

    const undoButton = screen.getByRole('button', { name: 'Undo' });
    expect(undoButton).not.toBeDisabled();
    await user.click(undoButton);

    await waitFor(() =>
      expect(screen.getByRole('button', { name: /Project: Untitled Project/ })).toBeInTheDocument(),
    );

    const redoButton = screen.getByRole('button', { name: 'Redo' });
    expect(redoButton).not.toBeDisabled();
    await user.click(redoButton);

    await waitFor(() =>
      expect(screen.getByRole('button', { name: /Project: My Project/ })).toBeInTheDocument(),
    );
  });
});
