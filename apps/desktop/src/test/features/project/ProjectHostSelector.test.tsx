// @vitest-environment jsdom

import '@testing-library/jest-dom/vitest';
import { cleanup, fireEvent, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { HostConnectionState, ProjectState } from '@/model/generated';
import { defaultProjectState } from '@/native/preview/fixtures';
import { openProjectPackage } from '@/native/dialog';
import { createSession } from '@/session/session-context';
import { ControlledProjectHostSelector } from '@/test/support/project-host-selector';
import { createFakeNativeApi, type FakeNativeApi } from '@/test/support/fake-native-api';
import { createTestSession, renderWithSession } from '@/test/support/session-provider';

vi.mock('@/native/dialog', () => ({
  openProjectPackage: vi.fn().mockResolvedValue(null),
}));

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

const attached: HostConnectionState = {
  mode: 'attached',
  generation: 4,
  dataRoot: 'C:\\Riffra',
  instanceId: 'desktop-host',
  pid: 12,
  reason: null,
};

async function renderSelector({
  state = attached,
  projectState = defaultProjectState(),
  hostError = null,
}: {
  state?: HostConnectionState;
  projectState?: ProjectState | null;
  hostError?: string | null;
} = {}) {
  const api = createFakeNativeApi({
    bootstrapState: { projectState: projectState ?? defaultProjectState() },
    hostConnection: state,
    responses: { getHostConnectionState: state },
  });
  // Without a Project state the app has connected but not yet bootstrapped.
  const testSession = projectState === null ? createSession(api) : createTestSession(api);
  const { store } = testSession;
  store.dispatchHostEvent({ type: 'hostConnectionChanged', state, bootstrap: null, error: null });
  if (hostError) store.dispatchHostEvent({ type: 'hostErrorChanged', error: hostError });
  renderWithSession(<ControlledProjectHostSelector />, { api, session: testSession });
  return { api, session: testSession };
}

describe('ProjectHostSelector', () => {
  it('positions the dialog within the viewport and restores focus on Escape', async () => {
    const user = userEvent.setup();
    await renderSelector();
    const trigger = screen.getByRole('button', { name: /Project: Untitled Project/ });
    vi.spyOn(trigger, 'getBoundingClientRect').mockReturnValue({
      left: 950,
      top: 700,
      bottom: 730,
    } as DOMRect);
    vi.spyOn(HTMLElement.prototype, 'scrollHeight', 'get').mockReturnValue(300);
    await user.click(trigger);
    const dialog = screen.getByRole('dialog', { name: 'Project and Host' });
    expect(dialog.style.left).toBe('700px');
    expect(dialog.style.top).toBe('396px');
    vi.spyOn(trigger, 'getBoundingClientRect').mockReturnValue({
      left: 20,
      top: 10,
      bottom: 40,
    } as DOMRect);
    fireEvent.scroll(window);
    expect(dialog.style.left).toBe('20px');
    expect(dialog.style.top).toBe('44px');
    await user.keyboard('{Escape}');
    expect(trigger).toHaveFocus();
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
  });

  it('focuses Host controls when no Project is loaded', async () => {
    const user = userEvent.setup();
    await renderSelector({ projectState: null });
    const trigger = screen.getByRole('button', { name: 'Host: Riffra' });
    await user.click(trigger);
    expect(screen.getByRole('button', { name: 'Reconnect' })).toHaveFocus();
    await user.keyboard('{Escape}');
    expect(trigger).toHaveFocus();
  });

  it('shows the Project, its actions, and the connected Host status', async () => {
    const { api } = await renderSelector();
    const refresh = vi.spyOn(api, 'getHostConnectionState');

    fireEvent.click(screen.getByRole('button', { name: /Project: Untitled Project/ }));

    expect(screen.getByRole('textbox', { name: 'Project name' })).toBeInTheDocument();
    expect(screen.getByRole('textbox', { name: 'Search Projects' })).toHaveFocus();
    expect(screen.getByRole('button', { name: 'Import…' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Export…' })).toBeInTheDocument();
    const dialog = screen.getByRole('dialog');
    expect(within(dialog).getByText('Riffra')).toBeInTheDocument();
    expect(within(dialog).getByText('PID 12 · C:\\Riffra')).toBeInTheDocument();
    expect(refresh).toHaveBeenCalledOnce();
  });

  it('lists Projects by most recent update, or by name on request', async () => {
    const project = (projectId: string, name: string, updatedAtMs: number) => ({
      projectId,
      name,
      updatedAtMs,
      error: null,
    });
    const projectState = {
      activeProjectId: 'gamma',
      projects: [
        project('beta', 'Beta', 1),
        project('gamma', 'Gamma', 3),
        project('alpha', 'Alpha', 2),
      ],
    };
    const user = userEvent.setup();
    await renderSelector({ projectState });
    const listedNames = () =>
      within(screen.getByRole('group', { name: 'Projects' }))
        .getAllByRole('button')
        .map((item) => item.querySelector('span')?.textContent);

    await user.click(screen.getByRole('button', { name: /Project: Gamma/ }));
    const byRecent = listedNames();
    await user.click(screen.getByRole('button', { name: 'Name' }));

    expect(byRecent).toEqual(['Gamma', 'Alpha', 'Beta']);
    expect(listedNames()).toEqual(['Alpha', 'Beta', 'Gamma']);
  });

  it('deletes a non-active Project from the context menu or the Delete key, after confirmation', async () => {
    const projectState = {
      ...defaultProjectState(),
      projects: [
        ...defaultProjectState().projects,
        { projectId: 'night', name: 'Night Circuit', updatedAtMs: 1, error: null },
        { projectId: 'dawn', name: 'Dawn', updatedAtMs: 1, error: null },
      ],
    };
    const user = userEvent.setup();
    const { api } = await renderSelector({ projectState });
    const deleteProject = vi.spyOn(api, 'deleteProject');
    const openPanel = () =>
      user.click(screen.getByRole('button', { name: /Project: Untitled Project/ }));
    const row = (name: RegExp) =>
      within(screen.getByRole('group', { name: 'Projects' })).getByRole('button', { name });
    const confirmDelete = () =>
      user.click(
        within(screen.getByRole('dialog', { name: 'Delete Project permanently?' })).getByRole(
          'button',
          { name: 'Delete' },
        ),
      );

    await openPanel();
    fireEvent.contextMenu(row(/Untitled Project/));
    const activeItemDisabled = screen
      .getByRole('menuitem', { name: 'Delete…' })
      .hasAttribute('disabled');
    await user.keyboard('{Escape}');
    await openPanel();
    fireEvent.contextMenu(row(/Night Circuit/));
    await user.click(screen.getByRole('menuitem', { name: 'Delete…' }));
    const calledBeforeConfirm = deleteProject.mock.calls.length;
    await confirmDelete();
    await openPanel();
    const deleteKeyLeftToOthers = fireEvent.keyDown(row(/Dawn/), { key: 'Delete' });
    await confirmDelete();

    expect(activeItemDisabled).toBe(true);
    expect(calledBeforeConfirm).toBe(0);
    expect(deleteKeyLeftToOthers).toBe(false);
    expect(deleteProject.mock.calls).toEqual([['night'], ['dawn']]);
  });

  it('opens the first matching Project on Enter, but not on an IME confirmation', async () => {
    const projectState = {
      ...defaultProjectState(),
      projects: [
        ...defaultProjectState().projects,
        { projectId: 'night', name: 'Night Circuit', updatedAtMs: 1, error: null },
      ],
    };
    const user = userEvent.setup();
    const { api } = await renderSelector({ projectState });
    const openProject = vi.spyOn(api, 'openProject');

    await user.click(screen.getByRole('button', { name: /Project: Untitled Project/ }));
    await user.keyboard('night');
    const search = screen.getByRole('textbox', { name: 'Search Projects' });
    fireEvent.keyDown(search, { key: 'Enter', isComposing: true });
    const openedWhileComposing = openProject.mock.calls.length;
    await user.keyboard('{Enter}');

    expect(openedWhileComposing).toBe(0);
    expect(openProject).toHaveBeenCalledWith('night');
  });

  it('routes the external package action through Import Project', async () => {
    const { api } = await renderSelector();
    const importProject = vi.spyOn(api, 'importProject');
    vi.mocked(openProjectPackage).mockResolvedValueOnce('D:\\packages\\Song.riffra');
    const user = userEvent.setup();

    await user.click(screen.getByRole('button', { name: /Project: Untitled Project/ }));
    await user.click(screen.getByRole('button', { name: 'Import…' }));

    await waitFor(() => expect(importProject).toHaveBeenCalledWith('D:\\packages\\Song.riffra'));
  });

  it('commits an inline Project rename on Enter', async () => {
    const { api } = await renderSelector();
    const renameProject = vi.spyOn(api, 'renameProject');
    const user = userEvent.setup();

    await user.click(screen.getByRole('button', { name: /Project: Untitled Project/ }));
    const nameInput = screen.getByRole('textbox', { name: 'Project name' });
    await user.clear(nameInput);
    await user.type(nameInput, 'My Project');
    await user.keyboard('{Enter}');

    expect(renameProject).toHaveBeenCalledOnce();
    expect(renameProject).toHaveBeenCalledWith('My Project');
  });

  it('commits a pending Project rename when the selector closes from outside', async () => {
    const { api } = await renderSelector();
    const renameProject = vi.spyOn(api, 'renameProject');
    const user = userEvent.setup();

    await user.click(screen.getByRole('button', { name: /Project: Untitled Project/ }));
    const nameInput = screen.getByRole('textbox', { name: 'Project name' });
    await user.clear(nameInput);
    await user.type(nameInput, 'My Project');
    await user.click(document.body);

    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
    expect(renameProject).toHaveBeenCalledOnce();
    expect(renameProject).toHaveBeenCalledWith('My Project');
  });

  it('keeps the selector open and reports the failure when Host reconnect fails', async () => {
    const { api } = await renderSelector();
    const reconnectHost = vi
      .spyOn(api, 'reconnectHost')
      .mockRejectedValue(new Error('Host reconnect failed'));
    const user = userEvent.setup();

    await user.click(screen.getByRole('button', { name: /Project: Untitled Project/ }));
    await user.click(screen.getByRole('button', { name: 'Reconnect' }));

    await waitFor(() => expect(reconnectHost).toHaveBeenCalledOnce());
    expect(screen.getByRole('dialog')).toBeInTheDocument();
    expect(screen.getByText('Host reconnect failed')).toBeInTheDocument();
  });

  it('keeps the selector open and reports the failure when the Project changes', async () => {
    const projectState = {
      ...defaultProjectState(),
      projects: [
        ...defaultProjectState().projects,
        {
          projectId: '01900000-0000-7000-8000-000000000002',
          name: 'Unreadable Project',
          updatedAtMs: 1,
          error: null,
        },
      ],
    };
    const { api } = await renderSelector({ projectState });
    const openProject = vi
      .spyOn(api, 'openProject')
      .mockRejectedValue(new Error('audio definition schema is unsupported'));
    const createProject = vi.spyOn(api, 'createProject').mockRejectedValue(new Error('disk full'));
    const user = userEvent.setup();

    await user.click(screen.getByRole('button', { name: /Project: Untitled Project/ }));
    await user.click(screen.getByRole('button', { name: /Unreadable Project/ }));

    await waitFor(() =>
      expect(openProject).toHaveBeenCalledWith(projectState.projects[1]!.projectId),
    );
    expect(screen.getByRole('dialog')).toBeInTheDocument();
    expect(
      screen.getByText('Project opening failed: audio definition schema is unsupported'),
    ).toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: 'New Project' }));

    await waitFor(() => expect(createProject).toHaveBeenCalledOnce());
    expect(screen.getByRole('dialog')).toBeInTheDocument();
    expect(screen.getByText('Project creation failed: disk full')).toBeInTheDocument();
  });

  it('offers reconnect when the active Host is disconnected', async () => {
    const state: HostConnectionState = {
      ...attached,
      mode: 'disconnected',
      generation: 5,
      reason: 'Host event connection closed',
    };
    const { api } = await renderSelector({ state });
    const reconnect = vi.spyOn(api, 'reconnectHost');
    const user = userEvent.setup();

    await user.click(screen.getByRole('button', { name: /Project: Untitled Project/ }));

    expect(screen.getByText('Host event connection closed')).toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: 'Reconnect' }));

    await waitFor(() => expect(reconnect).toHaveBeenCalledOnce());
  });
});

// Keeps the FakeNativeApi type in this file's imports explicit for spies above.
export type { FakeNativeApi };
