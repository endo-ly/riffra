// @vitest-environment jsdom

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { HostBootstrap, HostConnectionChangedEvent, ProjectState } from '@/model/generated';
import { defaultSession } from '@/native/preview/fixtures';
import { deferred } from '@/native/connection';
import { WebHostChannel } from '@/native/channel/web-channel';
import { NativeCommandError } from '@/native/invoke';
import { createFakeNativeApi } from '@/test/support/fake-native-api';

class FakeWebSocket {
  static instances: FakeWebSocket[] = [];

  readonly url: string;
  onopen: ((event: Event) => void) | null = null;
  onmessage: ((event: MessageEvent) => void) | null = null;
  onerror: ((event: Event) => void) | null = null;
  onclose: ((event: CloseEvent) => void) | null = null;
  closed = false;

  constructor(url: string) {
    this.url = url;
    FakeWebSocket.instances.push(this);
  }

  open(): void {
    this.onopen?.(new Event('open'));
  }

  receive(event: string, payload: unknown): void {
    this.onmessage?.({ data: JSON.stringify({ event, payload }) } as MessageEvent);
  }

  serverClose(code = 1012, reason = 'Host connection closed'): void {
    this.closed = true;
    this.onclose?.({ code, reason } as CloseEvent);
  }

  close(): void {
    this.closed = true;
    this.onclose?.({ code: 1000, reason: '' } as CloseEvent);
  }
}

function response(value: unknown, status = 200) {
  return Promise.resolve({
    ok: status >= 200 && status < 300,
    status,
    text: async () => JSON.stringify(value),
  } as Response);
}

const flush = async (turns = 8) => {
  for (let index = 0; index < turns; index += 1) await Promise.resolve();
};

function projectState(projectId: string, name = 'Song'): ProjectState {
  return {
    activeProjectId: projectId,
    projects: [{ projectId, name, updatedAtMs: 1, error: null }],
  };
}

const baseFake = createFakeNativeApi();

function hostBootstrap(projectId: string, name = 'Song'): HostBootstrap {
  return {
    canonical: {
      ...baseFake.bootstrapState.canonical,
      projectId,
      session: { ...defaultSession(), projectName: name },
    },
    projectState: projectState(projectId, name),
    pluginCatalog: [],
    runtimeStarted: true,
    runtimeStartupFinished: true,
    runtimeProjection: baseFake.runtimeProjection,
    audioStatus: baseFake.audio,
    recovered: false,
    safeMode: false,
    dataRoot: 'C:\\Riffra',
    scoreSync: { state: 'unlinked', projectId },
  };
}

interface FetchCall {
  command: string;
  expectedProjectId: string | null;
}

const fetchMock = vi.fn();
const channels: WebHostChannel[] = [];

function createChannel(): WebHostChannel {
  const channel = new WebHostChannel();
  channels.push(channel);
  return channel;
}

function calls(): FetchCall[] {
  return fetchMock.mock.calls.map(([, init]) => {
    const body = JSON.parse((init as RequestInit).body as string) as {
      command: string;
      expectedProjectId: string | null;
    };
    return { command: body.command, expectedProjectId: body.expectedProjectId };
  });
}

async function startChannel(
  bootstraps: ReturnType<typeof deferred<HostBootstrap>>[],
  events: HostConnectionChangedEvent[],
) {
  let bootstrapIndex = 0;
  fetchMock.mockImplementation((_path: string, init: RequestInit) => {
    const command = JSON.parse(init.body as string).command as string;
    if (command === 'host.bootstrap') {
      return bootstraps[bootstrapIndex++]!.promise.then((value) => response(value));
    }
    return response({ ok: true });
  });
  const channel = createChannel();
  await channel.listen<HostConnectionChangedEvent>('host-connection-changed', (event) =>
    events.push(event),
  );
  return channel;
}

describe('WebHostChannel', () => {
  beforeEach(() => {
    FakeWebSocket.instances = [];
    fetchMock.mockReset();
    vi.stubGlobal('WebSocket', FakeWebSocket);
    vi.stubGlobal('fetch', fetchMock);
  });

  afterEach(() => {
    for (const channel of channels.splice(0)) channel.dispose();
    vi.unstubAllGlobals();
    vi.useRealTimers();
  });

  it('buffers notifications until the bootstrap connection event is delivered, then flushes them in order', async () => {
    // Arrange
    const events: HostConnectionChangedEvent[] = [];
    const notifications: { event: string; payload: unknown }[] = [];
    const first = deferred<HostBootstrap>();
    const channel = await startChannel([first], events);
    await channel.listen<unknown>('canonical-state-changed', (payload) =>
      notifications.push({ event: 'canonical-state-changed', payload }),
    );
    await channel.listen<unknown>('project-state-changed', (payload) =>
      notifications.push({ event: 'project-state-changed', payload }),
    );
    const socket = FakeWebSocket.instances[0]!;
    socket.open();
    await flush();
    const bootstrap = hostBootstrap('project-1', 'First');

    // Act
    socket.receive('canonical-state-changed', { sequence: 1 });
    socket.receive('project-state-changed', projectState('project-1'));
    await flush();

    // Assert: nothing flows before the connection is attached
    expect(events).toHaveLength(0);
    expect(notifications).toEqual([]);

    first.resolve(bootstrap);
    await flush();
    expect(notifications).toEqual([
      { event: 'canonical-state-changed', payload: { sequence: 1 } },
      { event: 'project-state-changed', payload: projectState('project-1') },
    ]);
    expect(events).toHaveLength(1);
    expect(events[0]!.state.mode).toBe('attached');
    expect(events[0]!.state.generation).toBe(1);
    expect(events[0]!.bootstrap).toMatchObject({
      nativeAvailable: true,
      vst3Root: '',
      dataRoot: 'C:\\Riffra',
      hostConnection: events[0]!.state,
    });
  });

  it('reports a failed first connection, discards its late response and advances the generation on each reconnect', async () => {
    // Arrange
    const events: HostConnectionChangedEvent[] = [];
    const first = deferred<HostBootstrap>();
    const second = deferred<HostBootstrap>();
    const third = deferred<HostBootstrap>();
    const channel = await startChannel([first, second, third], events);
    const socket1 = FakeWebSocket.instances[0]!;
    socket1.open();
    await flush();
    const firstBootstrap = hostBootstrap('project-1', 'First');

    // Act: the connection dies before its bootstrap arrives, then a reconnect starts.
    socket1.serverClose(1012, 'Host restarted');
    const reconnect = channel.reconnect();
    await flush();
    const socket2 = FakeWebSocket.instances[1]!;
    socket2.open();
    await flush();
    second.resolve(hostBootstrap('project-1', 'Second'));
    await expect(reconnect).resolves.toMatchObject({ state: { generation: 1, mode: 'attached' } });
    await flush();

    // Assert: the stale response of the abandoned attempt changes nothing.
    first.resolve(firstBootstrap);
    await flush();
    expect(events).toHaveLength(2);
    expect(events[0]!.state).toMatchObject({ mode: 'disconnected', reason: 'Host restarted' });
    expect(events[1]!.bootstrap?.canonical.session.projectName).toBe('Second');

    // Act: another disconnect and reconnect advances the generation.
    socket2.serverClose(1012, 'Host restarted again');
    const secondReconnect = channel.reconnect();
    await flush();
    const socket3 = FakeWebSocket.instances[2]!;
    socket3.open();
    await flush();
    third.resolve(hostBootstrap('project-1', 'Third'));
    await expect(secondReconnect).resolves.toMatchObject({
      state: { generation: 2, mode: 'attached' },
    });
    await flush();

    // Assert
    expect(events.filter((event) => event.bootstrap !== null)).toHaveLength(2);
    expect(events.at(-1)!.state.generation).toBe(2);
  });

  it('starts a fresh connection when reconnect is called while attached', async () => {
    // Arrange
    const events: HostConnectionChangedEvent[] = [];
    const first = deferred<HostBootstrap>();
    const second = deferred<HostBootstrap>();
    const channel = await startChannel([first, second], events);
    const firstSocket = FakeWebSocket.instances[0]!;
    firstSocket.open();
    await flush();
    first.resolve(hostBootstrap('project-1', 'First'));
    await flush();

    // Act
    const reconnected = channel.reconnect();
    await flush();
    const secondSocket = FakeWebSocket.instances[1]!;
    secondSocket.open();
    await flush();
    second.resolve(hostBootstrap('project-1', 'Second'));
    await expect(reconnected).resolves.toMatchObject({
      state: { generation: 2, mode: 'attached' },
    });
    await flush();

    // Assert
    expect(firstSocket.closed).toBe(true);
    expect(secondSocket).not.toBe(firstSocket);
    expect(events.at(-1)?.bootstrap?.canonical.session.projectName).toBe('Second');
  });

  it('uses the Project ID from an activation response that arrives before its event', async () => {
    // Arrange
    const events: HostConnectionChangedEvent[] = [];
    const bootstrap = deferred<HostBootstrap>();
    const channel = await startChannel([bootstrap], events);
    const socket = FakeWebSocket.instances[0]!;
    socket.open();
    await flush();
    bootstrap.resolve(hostBootstrap('project-1', 'First'));
    await flush();
    const activation = {
      projectState: projectState('project-2', 'Second'),
      canonical: hostBootstrap('project-2', 'Second').canonical,
      recovered: false,
    };
    fetchMock.mockImplementation((_path: string, init: RequestInit) => {
      const command = JSON.parse(init.body as string).command as string;
      return response(command === 'project.open' ? activation : { ok: true });
    });

    // Act
    await channel.dispatch({
      command: 'project.open',
      params: { projectId: 'project-2' },
    } as never);
    await channel.dispatch({ command: 'history.list', params: {} });

    // Assert
    expect(calls().at(-1)).toEqual({ command: 'history.list', expectedProjectId: 'project-2' });
  });

  it('ignores an activation response that arrives after the connection changed', async () => {
    // Arrange
    const first = deferred<HostBootstrap>();
    const second = deferred<HostBootstrap>();
    let resolveOpen!: (value: unknown) => void;
    const openResponse = new Promise<unknown>((resolve) => {
      resolveOpen = resolve;
    });
    let bootstrapIndex = 0;
    fetchMock.mockImplementation((_path: string, init: RequestInit) => {
      const command = JSON.parse(init.body as string).command as string;
      if (command === 'host.bootstrap') {
        const bootstraps = [first, second];
        return bootstraps[bootstrapIndex++]!.promise.then((value) => response(value));
      }
      if (command === 'project.open') return openResponse.then((value) => response(value));
      return response({ ok: true });
    });
    const channel = createChannel();
    const socket = FakeWebSocket.instances[0]!;
    socket.open();
    await flush();
    first.resolve(hostBootstrap('project-1'));
    await flush();
    const opening = channel.dispatch({
      command: 'project.open',
      params: { projectId: 'project-2' },
    } as never);
    await flush();

    // Act: reconnect completes while the old activation response is still pending.
    const reconnected = channel.reconnect();
    await flush();
    const secondSocket = FakeWebSocket.instances[1]!;
    secondSocket.open();
    await flush();
    second.resolve(hostBootstrap('project-3'));
    await reconnected;
    await flush();
    resolveOpen({
      projectState: projectState('project-2'),
      canonical: hostBootstrap('project-2').canonical,
      recovered: false,
    });
    await opening;
    await channel.dispatch({ command: 'history.list', params: {} });

    // Assert
    expect(calls().at(-1)).toEqual({ command: 'history.list', expectedProjectId: 'project-3' });
  });

  it('sends the new active Project ID after project-activated and maps errors', async () => {
    // Arrange
    const events: HostConnectionChangedEvent[] = [];
    const bootstrap = deferred<HostBootstrap>();
    const channel = await startChannel([bootstrap], events);
    const socket = FakeWebSocket.instances[0]!;
    socket.open();
    await flush();
    bootstrap.resolve(hostBootstrap('project-1', 'First'));
    await flush();

    // Act: the Host activates another Project.
    socket.receive('project-activated', {
      projectState: projectState('project-2', 'Second'),
    });
    await channel.dispatch({ command: 'history.list', params: {} });

    // Assert
    expect(calls().at(-1)).toEqual({ command: 'history.list', expectedProjectId: 'project-2' });

    // Act: fetch and protocol failures become NativeCommandError values.
    fetchMock.mockRejectedValueOnce(new TypeError('offline'));
    await expect(channel.dispatch({ command: 'history.list', params: {} })).rejects.toMatchObject({
      code: 'hostUnavailable',
    });
    fetchMock.mockResolvedValueOnce(response({ code: 'conflict', message: 'state moved' }, 409));
    const conflict = channel.dispatch({ command: 'history.list', params: {} });
    await expect(conflict).rejects.toBeInstanceOf(NativeCommandError);
    await expect(conflict).rejects.toMatchObject({
      code: 'conflict',
      message: 'state moved',
    });
  });

  it('does not send drag previews while allowing asset and instrument previews', async () => {
    // Arrange
    const events: HostConnectionChangedEvent[] = [];
    const bootstrap = deferred<HostBootstrap>();
    const channel = await startChannel([bootstrap], events);
    const socket = FakeWebSocket.instances[0]!;
    socket.open();
    await flush();
    bootstrap.resolve(hostBootstrap('project-1'));
    await flush();
    const before = fetchMock.mock.calls.length;

    // Act: every drag-time preview resolves without a request.
    for (const [command, params] of [
      ['audio.master-gain.preview', { gainDb: -3 }],
      ['mixer.send.preview', {}],
      ['mixer.sidechain.preview', {}],
      ['mixer.channel.preview', {}],
      ['automation.preview', {}],
      ['effect.native.preview', {}],
      ['device.parameter.preview', {}],
    ] as const) {
      await expect(channel.dispatch({ command, params } as never)).resolves.toBeUndefined();
    }
    expect(fetchMock.mock.calls).toHaveLength(before);

    // Act: material previews still reach the Host.
    await channel.dispatch({
      command: 'asset.preview',
      params: { assetId: 'asset:1', startMs: 0, looped: false, gain: 0 },
    });
    await channel.dispatch({
      command: 'instrument.preview',
      params: { instrumentId: 'builtin:bass' },
    });

    // Assert
    expect(
      calls()
        .slice(-2)
        .map((call) => call.command),
    ).toEqual(['asset.preview', 'instrument.preview']);
    expect(channel.atComputer).toBe(false);
  });
});
