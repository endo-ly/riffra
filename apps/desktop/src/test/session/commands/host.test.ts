// @vitest-environment jsdom

import { waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { createHostConnectionApi } from '@/native/api/host-connection';
import type { HostConnectionBootstrap } from '@/native/api/host-connection';
import { HostBridge } from '@/native/invoke';
import { tauriHostChannel } from '@/native/channel/tauri-channel';
import { bindSessionRuntime } from '@/session/runtime';
import { createSession } from '@/session/session-context';
import { createFakeNativeApi } from '@/test/support/fake-native-api';

const tauriInvoke = vi.hoisted(() => vi.fn());
vi.mock('@tauri-apps/api/core', () => ({ invoke: tauriInvoke }));
vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn(async () => () => undefined) }));

let unbind: (() => void) | undefined;
afterEach(() => {
  unbind?.();
  unbind = undefined;
});

describe('host', () => {
  it('surfaces the disconnect reason from a connection event', async () => {
    // Arrange
    const api = createFakeNativeApi();
    const session = createSession(api);
    const mirror = () => session.store.getState().mirror;
    unbind = bindSessionRuntime(session);
    await waitFor(() => expect(mirror().hostConnection.mode).toBe('attached'));

    // Act
    api.emitHostConnectionChanged(
      { mode: 'disconnected', generation: 2, reason: 'Host event connection closed' },
      null,
    );

    // Assert
    await waitFor(() =>
      expect(mirror().hostConnection.reason).toBe('Host event connection closed'),
    );
    expect(mirror().hostError).toBe('Host event connection closed');
  });

  it('keeps the latest connection when a stale reconnect response arrives', async () => {
    // Arrange
    const fake = createFakeNativeApi();
    const bootstrap = await fake.bootstrap();
    const initialState = { ...(await fake.getHostConnectionState()), generation: 20 };
    const currentState = { ...initialState, mode: 'attached' as const, generation: 21 };
    let resolveFirstReconnect!: (result: HostConnectionBootstrap) => void;
    tauriInvoke.mockReset();
    tauriInvoke.mockImplementation((command: string) => {
      if (command === 'get_host_connection_state') return Promise.resolve(initialState);
      if (command === 'reconnect_host') {
        return new Promise<HostConnectionBootstrap>((resolve) => {
          resolveFirstReconnect = resolve;
        });
      }
      if (command === 'dispatch_control') return Promise.resolve('connected');
      throw new Error(`unexpected command: ${command}`);
    });
    const bridge = new HostBridge(tauriHostChannel);
    const session = createSession(Object.assign(fake, createHostConnectionApi(bridge)));
    const mirror = () => session.store.getState().mirror;
    const { host } = session.actions;
    unbind = bindSessionRuntime(session);
    await waitFor(() => expect(mirror().hostConnection).toEqual(initialState));

    // Act: a second reconnect completes before the first reconnect response lands.
    const firstReconnect = host.reconnect();
    await waitFor(() => expect(resolveFirstReconnect).toBeDefined());
    tauriInvoke.mockImplementation((command: string) => {
      if (command === 'reconnect_host') {
        return Promise.resolve({
          state: currentState,
          bootstrap: { ...bootstrap, hostConnection: currentState },
        });
      }
      if (command === 'dispatch_control') return Promise.resolve('connected');
      throw new Error(`unexpected command: ${command}`);
    });
    const secondReconnect = host.reconnect();
    await expect(secondReconnect).resolves.not.toBeNull();
    expect(mirror().hostConnection).toEqual(currentState);
    resolveFirstReconnect({
      state: { ...initialState, generation: 22, reason: 'stale' },
      bootstrap: { ...bootstrap, hostConnection: currentState },
    });

    // Assert: the stale native response and command result are both discarded.
    await expect(firstReconnect).resolves.toBeNull();
    await expect(
      bridge.run((channel) => channel.dispatch({ command: 'audio.status', params: {} })),
    ).resolves.toBe('connected');
    expect(mirror().hostConnection).toEqual(currentState);
    expect(mirror().hostReconnecting).toBe(false);
  });
});
