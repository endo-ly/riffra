import type {
  AssetId,
  BootstrapState,
  ControlCommand,
  HostBootstrap,
  HostConnectionBootstrap,
  HostConnectionChangedEvent,
  HostConnectionState,
  ProjectActivationResult,
} from '@/model/generated';
import { NativeCommandError, type NativeCommandErrorPayload } from '@/native/invoke';
import type { HostChannel } from './host-channel';

const COMMANDS_PATH = '/api/commands';
const EVENTS_PATH = '/api/events';
const AUDITIONS_PATH = '/api/auditions';

const RETRY_DELAYS_MS = [1_000, 2_000, 4_000, 8_000, 10_000];

interface HostEventFrame {
  readonly event: string;
  readonly payload: unknown;
}

type Listener = (payload: unknown) => void;

interface Deferred<T> {
  readonly promise: Promise<T>;
  resolve(value: T): void;
  reject(error: unknown): void;
}

function deferred<T>(): Deferred<T> {
  let resolve!: (value: T) => void;
  let reject!: (error: unknown) => void;
  const promise = new Promise<T>((done, fail) => {
    resolve = done;
    reject = fail;
  });
  return { promise, resolve, reject };
}

interface ConnectionAttempt {
  readonly socket: WebSocket;
  readonly buffered: HostEventFrame[];
  readonly opened: Deferred<void>;
  readonly result: Deferred<HostConnectionBootstrap>;
  live: boolean;
}

function disconnectedState(generation: number, reason: string | null = null): HostConnectionState {
  return {
    mode: 'disconnected',
    generation,
    dataRoot: null,
    instanceId: null,
    pid: null,
    reason,
  };
}

function bootstrapState(host: HostBootstrap, hostConnection: HostConnectionState): BootstrapState {
  return {
    canonical: host.canonical,
    projectState: host.projectState,
    pluginCatalog: host.pluginCatalog,
    runtimeStarted: host.runtimeStarted,
    runtimeStartupFinished: host.runtimeStartupFinished,
    recovered: host.recovered,
    safeMode: host.safeMode,
    nativeAvailable: true,
    dataRoot: host.dataRoot,
    vst3Root: '',
    scoreSync: host.scoreSync,
    hostConnection,
  };
}

function hostUnavailable(error: unknown): NativeCommandError {
  const message =
    error instanceof Error && error.message ? error.message : 'The Host could not be reached.';
  return new NativeCommandError({ code: 'hostUnavailable', message });
}

function isErrorPayload(value: unknown): value is NativeCommandErrorPayload & { code: string } {
  return (
    typeof value === 'object' &&
    value !== null &&
    'code' in value &&
    typeof value.code === 'string' &&
    'message' in value &&
    typeof value.message === 'string'
  );
}

/** Address of the audition file the web gateway serves for one render job. */
export function auditionAudioUrl(jobId: string): string {
  return `${AUDITIONS_PATH}/${encodeURIComponent(jobId)}/audio`;
}

function eventsUrl(): string {
  const url = new URL(EVENTS_PATH, window.location.href);
  url.protocol = url.protocol === 'https:' ? 'wss:' : 'ws:';
  return url.toString();
}

function closeReason(event: CloseEvent): string {
  return event.reason || `Host connection closed (${event.code})`;
}

/** Host channel through the HTTP command and event routes served by `riffra web`. */
export class WebHostChannel implements HostChannel {
  private state = disconnectedState(0);
  private projectId: string | null = null;
  private attempt: ConnectionAttempt | null = null;
  private retryTimer: ReturnType<typeof setTimeout> | null = null;
  private retryIndex = 0;
  private readonly listeners = new Map<string, Set<Listener>>();

  constructor() {
    window.addEventListener('online', this.handleOnline);
    document.addEventListener('visibilitychange', this.handleVisibilityChange);
    void this.startAttempt();
  }

  async dispatch(command: ControlCommand): Promise<unknown> {
    return this.command(command.command, command.params);
  }

  async bootstrap(): Promise<BootstrapState> {
    const host = (await this.command('host.bootstrap', {})) as HostBootstrap;
    const bootstrap = bootstrapState(host, this.state);
    this.projectId = bootstrap.projectState.activeProjectId;
    return bootstrap;
  }

  async connectionState(): Promise<HostConnectionState> {
    return { ...this.state };
  }

  reconnect(): Promise<HostConnectionBootstrap> {
    if (this.attempt) return this.attempt.result.promise;
    this.clearRetryTimer();
    return this.startAttempt();
  }

  async importMidiBytes(_name: string, _bytes: number[]): Promise<AssetId> {
    throw new NativeCommandError({
      code: 'unsupported',
      message: 'MIDI import is not available through the Companion.',
    });
  }

  listen<T>(event: string, callback: (payload: T) => void): Promise<() => void> {
    let callbacks = this.listeners.get(event);
    if (!callbacks) {
      callbacks = new Set();
      this.listeners.set(event, callbacks);
    }
    const listener: Listener = (payload) => callback(payload as T);
    callbacks.add(listener);
    return Promise.resolve(() => {
      const current = this.listeners.get(event);
      if (!current) return;
      current.delete(listener);
      if (current.size === 0) this.listeners.delete(event);
    });
  }

  private readonly handleOnline = () => {
    this.connectIfDisconnected();
  };

  private readonly handleVisibilityChange = () => {
    if (document.visibilityState === 'visible') this.connectIfDisconnected();
  };

  private connectIfDisconnected(): void {
    if (this.state.mode === 'attached' || this.attempt) return;
    this.clearRetryTimer();
    void this.startAttempt();
  }

  private startAttempt(): Promise<HostConnectionBootstrap> {
    if (this.attempt) return this.attempt.result.promise;
    const socket = new WebSocket(eventsUrl());
    const attempt: ConnectionAttempt = {
      socket,
      buffered: [],
      opened: deferred<void>(),
      result: deferred<HostConnectionBootstrap>(),
      live: false,
    };
    // Attempts without a caller report failure through the connection state.
    attempt.result.promise.catch(() => undefined);
    this.attempt = attempt;
    socket.onopen = () => {
      if (this.attempt !== attempt) return;
      attempt.opened.resolve();
    };
    socket.onmessage = (event: MessageEvent) => {
      if (this.attempt !== attempt) return;
      this.handleMessage(attempt, event);
    };
    socket.onclose = (event: CloseEvent) => {
      if (this.attempt !== attempt) return;
      this.failAttempt(
        attempt,
        new NativeCommandError({ code: 'hostUnavailable', message: closeReason(event) }),
      );
    };
    void this.runAttempt(attempt);
    return attempt.result.promise;
  }

  private async runAttempt(attempt: ConnectionAttempt): Promise<void> {
    try {
      await attempt.opened.promise;
      if (this.attempt !== attempt) return;
      const host = (await this.command('host.bootstrap', {})) as HostBootstrap;
      if (this.attempt !== attempt) return;
      const state: HostConnectionState = {
        mode: 'attached',
        generation: this.state.generation + 1,
        dataRoot: null,
        instanceId: null,
        pid: null,
        reason: null,
      };
      const bootstrap = bootstrapState(host, state);
      this.state = state;
      this.projectId = bootstrap.projectState.activeProjectId;
      this.retryIndex = 0;
      attempt.live = true;
      this.emitConnectionChanged({ state, bootstrap });
      attempt.result.resolve({ state, bootstrap });
      for (const frame of attempt.buffered.splice(0)) {
        if (this.attempt !== attempt) return;
        this.deliverFrame(frame);
      }
    } catch (error) {
      if (this.attempt !== attempt) return;
      this.failAttempt(attempt, error);
    }
  }

  private handleMessage(attempt: ConnectionAttempt, event: MessageEvent): void {
    let frame: HostEventFrame;
    try {
      frame = JSON.parse(String(event.data)) as HostEventFrame;
    } catch (error) {
      this.failAttempt(
        attempt,
        new NativeCommandError({
          code: 'hostUnavailable',
          message: 'Host event frame could not be read.',
          details: error,
        }),
      );
      return;
    }
    if (frame.event === 'state-resync-required') {
      this.failAttempt(
        attempt,
        new NativeCommandError({
          code: 'hostUnavailable',
          message: 'Host state must be reloaded.',
        }),
        true,
      );
      return;
    }
    if (!attempt.live) attempt.buffered.push(frame);
    else this.deliverFrame(frame);
  }

  private deliverFrame(frame: HostEventFrame): void {
    if (frame.event === 'project-activated') {
      const payload = frame.payload as Partial<ProjectActivationResult> | null;
      const projectId = payload?.projectState?.activeProjectId;
      if (typeof projectId === 'string') this.projectId = projectId;
    }
    const callbacks = this.listeners.get(frame.event);
    if (!callbacks) return;
    for (const callback of [...callbacks]) callback(frame.payload);
  }

  private failAttempt(attempt: ConnectionAttempt, error: unknown, immediate = false): void {
    if (this.attempt !== attempt) return;
    this.attempt = null;
    attempt.socket.close();
    attempt.opened.reject(error);
    attempt.result.reject(error);
    if (this.state.mode === 'attached') {
      this.state = disconnectedState(
        this.state.generation,
        error instanceof Error && error.message ? error.message : 'Host connection closed',
      );
      this.emitConnectionChanged({ state: this.state, bootstrap: null });
    }
    if (immediate) {
      this.clearRetryTimer();
      void this.startAttempt();
    } else {
      this.scheduleRetry();
    }
  }

  private scheduleRetry(): void {
    if (this.state.mode === 'attached' || this.attempt || this.retryTimer !== null) return;
    const delay = RETRY_DELAYS_MS[Math.min(this.retryIndex, RETRY_DELAYS_MS.length - 1)]!;
    this.retryIndex += 1;
    this.retryTimer = setTimeout(() => {
      this.retryTimer = null;
      if (this.state.mode === 'attached' || this.attempt) return;
      void this.startAttempt();
    }, delay);
  }

  private clearRetryTimer(): void {
    if (this.retryTimer === null) return;
    clearTimeout(this.retryTimer);
    this.retryTimer = null;
  }

  private emitConnectionChanged(event: HostConnectionChangedEvent): void {
    const callbacks = this.listeners.get('host-connection-changed');
    if (!callbacks) return;
    for (const callback of [...callbacks]) callback(event);
  }

  private async command(name: string, params: unknown): Promise<unknown> {
    let response: Response;
    try {
      response = await fetch(COMMANDS_PATH, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          command: name,
          params,
          expectedProjectId: this.projectId,
        }),
      });
    } catch (error) {
      throw hostUnavailable(error);
    }
    let text: string;
    try {
      text = await response.text();
    } catch (error) {
      throw hostUnavailable(error);
    }
    let payload: unknown = null;
    if (text) {
      try {
        payload = JSON.parse(text);
      } catch (error) {
        throw new NativeCommandError({
          code: 'hostUnavailable',
          message: 'Host returned an unreadable response.',
          details: error,
        });
      }
    }
    if (!response.ok) {
      if (isErrorPayload(payload)) throw new NativeCommandError(payload);
      throw new NativeCommandError({
        code: 'hostUnavailable',
        message: `Host request failed with status ${response.status}.`,
      });
    }
    return payload;
  }
}
