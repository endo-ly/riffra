// @vitest-environment jsdom

import { waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { hostConnectionApi } from '@/native/api/host-connection';
import type { HostConnectionBootstrap } from '@/native/api/host-connection';
import { invokeHost } from '@/native/invoke';
import { bindSessionRuntime } from '@/session/runtime';
import { createSessionStore } from '@/session/store';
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
    const store = createSessionStore(api);
    unbind = bindSessionRuntime(store, api);
    await waitFor(() => expect(store.getState().host.connection.mode).toBe('attached'));

    // Act
    api.emitHostConnectionChanged(
      { mode: 'disconnected', generation: 2, reason: 'Host event connection closed' },
      null,
    );

    // Assert
    await waitFor(() =>
      expect(store.getState().host.connection.reason).toBe('Host event connection closed'),
    );
    expect(store.getState().host.error).toBe('Host event connection closed');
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
      if (command === 'verification') return Promise.resolve('connected');
      throw new Error(`unexpected command: ${command}`);
    });
    const api = Object.assign(fake, hostConnectionApi);
    const store = createSessionStore(api);
    unbind = bindSessionRuntime(store, api);
    await waitFor(() => expect(store.getState().host.connection).toEqual(initialState));

    // Act: a second reconnect completes before the first reconnect response lands.
    const firstReconnect = store.getState().host.reconnect();
    await waitFor(() => expect(resolveFirstReconnect).toBeDefined());
    tauriInvoke.mockImplementation((command: string) => {
      if (command === 'reconnect_host') {
        return Promise.resolve({
          state: currentState,
          bootstrap: { ...bootstrap, hostConnection: currentState },
        });
      }
      if (command === 'verification') return Promise.resolve('connected');
      throw new Error(`unexpected command: ${command}`);
    });
    const secondReconnect = store.getState().host.reconnect();
    await expect(secondReconnect).resolves.not.toBeNull();
    expect(store.getState().host.connection).toEqual(currentState);
    resolveFirstReconnect({
      state: { ...initialState, generation: 22, reason: 'stale' },
      bootstrap: { ...bootstrap, hostConnection: currentState },
    });

    // Assert: the stale native response and store result are both discarded.
    await expect(firstReconnect).resolves.toBeNull();
    await expect(invokeHost('verification')).resolves.toBe('connected');
    expect(store.getState().host.connection).toEqual(currentState);
    expect(store.getState().host.reconnecting).toBe(false);
  });
});
