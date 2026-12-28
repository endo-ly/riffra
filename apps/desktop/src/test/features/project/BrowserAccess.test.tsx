// @vitest-environment jsdom

import '@testing-library/jest-dom/vitest';
import { act, cleanup, fireEvent, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { BrowserAccess } from '@/features/project/BrowserAccess';
import type { BrowserAccessMode, BrowserAccessState, HostConnectionState } from '@/model/generated';
import { createFakeNativeApi } from '@/test/support/fake-native-api';
import { renderDesktopApp } from '@/test/support/desktop-app';
import { stubResizeObserver } from '@/test/support/resize-observer';
import { createTestSession, renderWithSession } from '@/test/support/session-provider';

const on: BrowserAccessMode = {
  mode: 'on',
  url: 'https://riffra.example.ts.net:8447',
  login: 'tester@example.ts.net',
};
const failed: BrowserAccessMode = { mode: 'failed', reason: 'Tailscale is not installed.' };
const disconnected: HostConnectionState = {
  mode: 'disconnected',
  generation: 2,
  dataRoot: null,
  instanceId: null,
  pid: null,
  reason: 'Host stopped',
};

beforeEach(stubResizeObserver);
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

const stateCases: {
  name: string;
  access: BrowserAccessMode;
  hostConnected: boolean;
  checked: boolean;
  disabled: boolean;
  portVisible: boolean;
}[] = [
  {
    name: 'off',
    access: { mode: 'off' },
    hostConnected: true,
    checked: false,
    disabled: false,
    portVisible: true,
  },
  {
    name: 'starting',
    access: { mode: 'starting' },
    hostConnected: true,
    checked: true,
    disabled: true,
    portVisible: false,
  },
  {
    name: 'on',
    access: on,
    hostConnected: true,
    checked: true,
    disabled: false,
    portVisible: false,
  },
  {
    name: 'stopping',
    access: { mode: 'stopping' },
    hostConnected: true,
    checked: false,
    disabled: true,
    portVisible: false,
  },
  {
    name: 'failed',
    access: failed,
    hostConnected: true,
    checked: false,
    disabled: false,
    portVisible: true,
  },
  {
    name: 'off while disconnected',
    access: { mode: 'off' },
    hostConnected: false,
    checked: false,
    disabled: true,
    portVisible: true,
  },
  {
    name: 'failed while disconnected',
    access: failed,
    hostConnected: false,
    checked: false,
    disabled: true,
    portVisible: true,
  },
  {
    name: 'on while disconnected',
    access: on,
    hostConnected: false,
    checked: true,
    disabled: false,
    portVisible: false,
  },
];

describe('BrowserAccess', () => {
  it.each(stateCases)(
    'shows $name with switch checked=$checked, disabled=$disabled, and port visible=$portVisible',
    ({ access, hostConnected, checked, disabled, portVisible }) => {
      // Arrange
      const api = createFakeNativeApi({
        ...(hostConnected ? {} : { hostConnection: disconnected }),
      });
      const session = createTestSession(api);
      session.store.dispatchHostEvent({
        type: 'browserAccessChanged',
        state: { revision: 1, port: 8447, access },
      });

      // Act
      renderWithSession(<BrowserAccess />, { api, session });

      // Assert
      const toggle = screen.getByRole('switch', { name: 'Browser access' });
      if (checked) expect(toggle).toBeChecked();
      else expect(toggle).not.toBeChecked();
      if (disabled) expect(toggle).toBeDisabled();
      else expect(toggle).toBeEnabled();
      const port = screen.queryByLabelText('Port');
      if (portVisible) expect(port).toBeInTheDocument();
      else expect(port).not.toBeInTheDocument();
      if (access.mode === 'on') {
        expect(screen.getByText(access.url)).toBeInTheDocument();
        expect(screen.getByRole('button', { name: 'Copy' })).toBeInTheDocument();
        expect(screen.getByRole('img', { name: 'Browser access QR code' })).toBeInTheDocument();
        expect(screen.getByText(`Signed in as ${access.login}`)).toBeInTheDocument();
        expect(
          screen.getByText('Keeps running in the tray after you close the window.'),
        ).toBeInTheDocument();
      } else if (access.mode === 'failed') {
        expect(screen.getByRole('alert')).toHaveTextContent(access.reason);
      } else if (access.mode === 'starting' || access.mode === 'stopping') {
        expect(
          screen.getByText(access.mode === 'starting' ? 'Starting…' : 'Stopping…'),
        ).toBeInTheDocument();
      } else {
        expect(screen.queryByRole('alert')).not.toBeInTheDocument();
        expect(screen.queryByRole('img')).not.toBeInTheDocument();
      }
    },
  );

  it('starts and stops browser access from the switch', async () => {
    // Arrange
    const api = createFakeNativeApi();
    api.setResponse('startBrowserAccess', { revision: 2, port: 8447, access: on });
    api.setResponse('stopBrowserAccess', {
      revision: 3,
      port: 8447,
      access: { mode: 'off' },
    });
    const session = createTestSession(api);
    renderWithSession(<BrowserAccess />, { api, session });

    // Act
    fireEvent.click(screen.getByRole('switch', { name: 'Browser access' }));

    // Assert
    await waitFor(() => expect(api.calls).toContain('startBrowserAccess'));
    expect(await screen.findByText(on.url)).toBeInTheDocument();
    expect(screen.getByRole('switch', { name: 'Browser access' })).toBeChecked();

    // Act
    fireEvent.click(screen.getByRole('switch', { name: 'Browser access' }));

    // Assert
    await waitFor(() => expect(api.calls).toContain('stopBrowserAccess'));
    await waitFor(() => expect(screen.queryByText(on.url)).not.toBeInTheDocument());
    expect(screen.getByRole('switch', { name: 'Browser access' })).not.toBeChecked();
  });

  it('commits the port before starting and rejects invalid values', async () => {
    // Arrange
    const user = userEvent.setup();
    const api = createFakeNativeApi();
    let resolvePort: (state: BrowserAccessState) => void = () => undefined;
    api.setResponse(
      'setBrowserAccessPort',
      () =>
        new Promise<BrowserAccessState>((resolve) => {
          resolvePort = resolve;
        }),
    );
    api.setResponse('startBrowserAccess', {
      revision: 3,
      port: 9000,
      access: {
        mode: 'on',
        url: 'https://riffra.example.ts.net:9000',
        login: 'tester@example.ts.net',
      },
    });
    const session = createTestSession(api);
    renderWithSession(<BrowserAccess />, { api, session });
    const port = screen.getByLabelText('Port');
    const toggle = screen.getByRole('switch', { name: 'Browser access' });

    // Act: an invalid value reverts without calling the shell.
    await user.clear(port);
    await user.type(port, '70000');
    await user.keyboard('{Enter}');

    // Assert
    expect(port).toHaveValue(8447);
    expect(api.calls).not.toContain('setBrowserAccessPort');

    // Act: an unchanged value also sends nothing.
    await user.clear(port);
    await user.type(port, '8447');
    await user.keyboard('{Enter}');
    expect(api.calls).not.toContain('setBrowserAccessPort');

    // Act: type a new port and press the switch directly.
    await user.clear(port);
    await user.type(port, '9000');
    await user.click(toggle);
    await waitFor(() => expect(api.calls).toContain('setBrowserAccessPort'));

    // Assert: starting waits for the port change.
    expect(api.calls).not.toContain('startBrowserAccess');
    await act(async () => {
      resolvePort({ revision: 2, port: 9000, access: { mode: 'off' } });
    });
    await waitFor(() => expect(api.calls).toContain('startBrowserAccess'));
    expect(api.calls.indexOf('setBrowserAccessPort')).toBeLessThan(
      api.calls.indexOf('startBrowserAccess'),
    );
    expect(await screen.findByText('https://riffra.example.ts.net:9000')).toBeInTheDocument();
  });

  it('follows shell notifications and ignores an older revision', async () => {
    // Arrange
    const api = createFakeNativeApi({
      browserAccess: { revision: 4, port: 8447, access: on },
    });
    renderDesktopApp(api);
    await screen.findByTitle('Browser access is on');

    // Act
    act(() => api.emitBrowserAccessChanged({ revision: 3, port: 8447, access: failed }));

    // Assert
    expect(screen.getByTitle('Browser access is on')).toBeInTheDocument();

    // Act
    act(() => api.emitBrowserAccessChanged({ revision: 5, port: 8447, access: failed }));

    // Assert
    expect(screen.queryByTitle('Browser access is on')).not.toBeInTheDocument();
  });

  it('opens from the command palette and keeps the panel open', async () => {
    // Arrange
    const api = createFakeNativeApi({
      browserAccess: { revision: 5, port: 8447, access: on },
    });
    const user = userEvent.setup();
    renderDesktopApp(api);
    await screen.findByRole('main');
    await waitFor(() => expect(screen.getByTitle('Browser access is on')).toBeInTheDocument());

    // Act
    await user.keyboard('{Control>}k{/Control}');
    await screen.findByRole('dialog', { name: 'Command palette' });
    await user.click(screen.getByRole('button', { name: /Browser access/ }));

    // Assert
    const panel = await screen.findByRole('dialog', { name: 'Project and Host' });
    expect(within(panel).getByRole('switch', { name: 'Browser access' })).toBeChecked();
    expect(screen.queryByRole('dialog', { name: 'Command palette' })).not.toBeInTheDocument();
    expect(screen.getByTitle('Browser access is on')).toBeInTheDocument();
  });

  it('shows no browser access UI or calls its API in a browser', async () => {
    // Arrange
    const api = createFakeNativeApi({
      atComputer: false,
      browserAccess: { revision: 5, port: 8447, access: on },
    });
    renderDesktopApp(api);
    await screen.findByRole('main');

    // Act
    fireEvent.click(screen.getByRole('button', { name: /Project: Untitled Project/ }));
    const panel = await screen.findByRole('dialog', { name: 'Project and Host' });
    fireEvent.keyDown(window, { key: 'k', ctrlKey: true });
    await screen.findByRole('dialog', { name: 'Command palette' });

    // Assert
    expect(within(panel).queryByText('Browser access')).not.toBeInTheDocument();
    expect(screen.queryByText('Browser access')).not.toBeInTheDocument();
    expect(screen.queryByTitle('Browser access is on')).not.toBeInTheDocument();
    expect(api.calls).not.toContain('onBrowserAccessChanged');
    expect(api.calls).not.toContain('getBrowserAccessState');
  });
});
