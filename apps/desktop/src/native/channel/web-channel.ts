import type {
  AssetId,
  BootstrapState,
  ControlCommand,
  HostBootstrap,
  HostConnectionBootstrap,
  HostConnectionChangedEvent,
  HostConnectionState,
  TransportStatus,
} from '@/model/generated';
import { NativeCommandError, type NativeCommandErrorPayload } from '@/native/invoke';
import { deferred, ReconnectTimer, webSocketUrl, type Deferred } from '@/native/connection';
import { HeardTransport } from '@/native/output/heard-transport';
import { WebHostOutput } from '@/native/output/web-host-output';
import type { HostChannel } from './host-channel';

const COMMANDS_PATH = '/api/commands';
const EVENTS_PATH = '/api/events';

const DRAG_PREVIEW_COMMANDS: ReadonlySet<ControlCommand['command']> = new Set([
  'audio.master-gain.preview',
  'mixer.send.preview',
  'mixer.sidechain.preview',
  'mixer.channel.preview',
  'automation.preview',
  'effect.native.preview',
  'device.parameter.preview',
]);

interface HostEventFrame {
  readonly event: string;
  readonly payload: unknown;
}

type Listener = (payload: unknown) => void;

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

function closeReason(event: CloseEvent): string {
  return event.reason || `Host connection closed (${event.code})`;
}

function activatedProjectId(payload: unknown): string | null {
  if (typeof payload !== 'object' || payload === null) return null;
  const projectState = (payload as { projectState?: unknown }).projectState;
  if (typeof projectState !== 'object' || projectState === null) return null;
  const projectId = (projectState as { activeProjectId?: unknown }).activeProjectId;
  return typeof projectId === 'string' ? projectId : null;
}

/** Host channel through the HTTP command and event routes served by `riffra web`. */
export class WebHostChannel implements HostChannel {
  readonly atComputer = false;
  readonly output: WebHostOutput;
  private state = disconnectedState(0);
  private projectId: string | null = null;
  private attempt: ConnectionAttempt | null = null;
  private readonly retry = new ReconnectTimer();
  private readonly listeners = new Map<string, Set<Listener>>();
  private readonly heard: HeardTransport;

  constructor() {
    this.heard = new HeardTransport((status) => this.deliverTransport(status));
    this.output = new WebHostOutput({
      blockHeard: (clockGeneration, audioClockSample, outputLatencySeconds) => {
        this.heard.heard(clockGeneration, audioClockSample, outputLatencySeconds);
      },
      bufferedChanged: (buffered) => this.heard.setBuffered(buffered),
    });
    this.output.subscribe(() => {
      this.heard.setListening(this.output.state.kind === 'listening');
    });
    window.addEventListener('online', this.handleOnline);
    document.addEventListener('visibilitychange', this.handleVisibilityChange);
    void this.startAttempt();
  }

  /** Releases connection attempts and window/document subscriptions owned by this channel. */
  dispose(): void {
    this.retry.reset();
    window.removeEventListener('online', this.handleOnline);
    document.removeEventListener('visibilitychange', this.handleVisibilityChange);
    const attempt = this.attempt;
    this.attempt = null;
    if (attempt) {
      attempt.socket.onopen = null;
      attempt.socket.onmessage = null;
      attempt.socket.onclose = null;
      attempt.socket.close();
      const error = new NativeCommandError({
        code: 'hostUnavailable',
        message: 'Host connection was closed.',
      });
      attempt.opened.reject(error);
      attempt.result.reject(error);
    }
    this.listeners.clear();
    this.output.dispose();
  }

  async dispatch(command: ControlCommand): Promise<unknown> {
    if (DRAG_PREVIEW_COMMANDS.has(command.command)) return undefined;
    if (command.command === 'transport.seek' || command.command === 'transport.go-to-start') {
      this.heard.noteSeekCommand();
    }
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
    this.retry.clear();
    const current = this.attempt;
    if (current) {
      this.attempt = null;
      current.socket.onopen = null;
      current.socket.onmessage = null;
      current.socket.onclose = null;
      current.socket.close();
      const error = new NativeCommandError({
        code: 'hostUnavailable',
        message: 'Host connection was replaced.',
      });
      current.opened.reject(error);
      current.result.reject(error);
    }
    return this.startAttempt();
  }

  async importMidiBytes(_name: string, _bytes: number[]): Promise<AssetId> {
    throw new NativeCommandError({
      code: 'unsupported',
      message: 'MIDI import is not available in this browser.',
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
    this.retry.clear();
    void this.startAttempt();
  }

  private startAttempt(): Promise<HostConnectionBootstrap> {
    if (this.attempt) return this.attempt.result.promise;
    const socket = new WebSocket(webSocketUrl(EVENTS_PATH).toString());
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
      this.retry.reset();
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
    if (frame.event === 'transport-status') {
      this.heard.accept(frame.payload as TransportStatus);
      return;
    }
    this.deliverPayload(frame.event, frame.payload);
  }

  private deliverTransport(status: TransportStatus): void {
    this.output.setTransportPlaying(status.state === 'playing');
    this.deliverPayload('transport-status', status);
  }

  private deliverPayload(event: string, payload: unknown): void {
    if (event === 'project-activated') {
      const projectId = activatedProjectId(payload);
      if (projectId !== null) this.projectId = projectId;
    }
    const callbacks = this.listeners.get(event);
    if (!callbacks) return;
    for (const callback of [...callbacks]) callback(payload);
  }

  private failAttempt(attempt: ConnectionAttempt, error: unknown, immediate = false): void {
    if (this.attempt !== attempt) return;
    this.attempt = null;
    attempt.socket.close();
    attempt.opened.reject(error);
    attempt.result.reject(error);
    const reason =
      error instanceof Error && error.message ? error.message : 'Host connection closed';
    // The first connection has no attached state to lose, but its failure is news as well.
    if (this.state.mode === 'attached' || this.state.reason !== reason) {
      this.state = disconnectedState(this.state.generation, reason);
      this.emitConnectionChanged({ state: this.state, bootstrap: null });
    }
    if (immediate) {
      this.retry.clear();
      void this.startAttempt();
    } else {
      this.scheduleRetry();
    }
  }

  private scheduleRetry(): void {
    if (this.state.mode === 'attached' || this.attempt || this.retry.active) return;
    this.retry.schedule(() => {
      if (this.state.mode === 'attached' || this.attempt) return;
      void this.startAttempt();
    });
  }

  private emitConnectionChanged(event: HostConnectionChangedEvent): void {
    const callbacks = this.listeners.get('host-connection-changed');
    if (!callbacks) return;
    for (const callback of [...callbacks]) callback(event);
  }

  private async command(name: string, params: unknown): Promise<unknown> {
    const stateGeneration = this.state.generation;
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
    const projectId = activatedProjectId(payload);
    if (projectId !== null && this.state.generation === stateGeneration) this.projectId = projectId;
    return payload;
  }
}
