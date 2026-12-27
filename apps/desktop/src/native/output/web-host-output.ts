import { deferred, ReconnectTimer, webSocketUrl, type Deferred } from '@/native/connection';
import { logNativeError } from '@/native/invoke';
import { HostOutputStoppedError, type HostOutput, type HostOutputState } from './host-output';
import { decodeOutputFrame } from './output-frame';
import type { PlaybackFromWorkletMessage, PlaybackToWorkletMessage } from './playout-messages';
import workletUrl from './playout.worklet.ts?worker&url';

const PROCESSOR_NAME = 'riffra-playout';
const SOCKET_OPEN = 1;
const INITIAL_FAILURE_REASON = 'The computer could not send its sound to this device.';
const SILENCE_RETRY_MS = 1_000;

interface OutputConnection {
  readonly silenceDevice: boolean;
  socket: WebSocket | null;
  previous: OutputConnection | null;
  opened: boolean;
  replacedBySelf: boolean;
}

interface OutputObserver {
  blockHeard(clockGeneration: number, audioClockSample: number, outputLatencySeconds: number): void;
  bufferedChanged(buffered: boolean): void;
}

function outputUrl(silenceDevice: boolean): string {
  const url = webSocketUrl('/api/output');
  url.searchParams.set('silenceDevice', String(silenceDevice));
  return url.toString();
}

function closeReason(event: CloseEvent): string {
  return event.reason || `Host output closed (${event.code})`;
}

function sameState(left: HostOutputState, right: HostOutputState): boolean {
  if (left.kind !== right.kind) return false;
  return left.kind !== 'failed' || right.kind !== 'failed' || left.reason === right.reason;
}

/** Host output played through an AudioContext backed by the `/api/output` stream. */
export class WebHostOutput implements HostOutput {
  private stateValue: HostOutputState = { kind: 'idle' };
  private readonly listeners = new Set<() => void>();
  private readonly waiters: Deferred<void>[] = [];
  private connection: OutputConnection | null = null;
  private context: AudioContext | null = null;
  private workletNode: AudioWorkletNode | null = null;
  private readonly retry = new ReconnectTimer();
  private silenceRetry: ReturnType<typeof setTimeout> | null = null;
  private desiredSilence = false;
  private established = false;
  private transportPlaying = false;
  private wakeLock: WakeLockSentinel | null = null;
  private wakeLockRequesting = false;

  private readonly observer: OutputObserver;

  constructor(observer: OutputObserver) {
    this.observer = observer;
    window.addEventListener('online', this.handleOnline);
    document.addEventListener('visibilitychange', this.handleVisibilityChange);
  }

  get state(): HostOutputState {
    return this.stateValue;
  }

  subscribe(listener: () => void): () => void {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  }

  start(silenceDevice: boolean): Promise<void> {
    if (this.stateValue.kind === 'listening') {
      this.resumeAudio();
      return Promise.resolve();
    }
    const waiter = deferred<void>();
    this.waiters.push(waiter);
    this.desiredSilence = silenceDevice;

    if (this.stateValue.kind === 'idle' || this.stateValue.kind === 'failed') {
      this.established = false;
      this.retry.reset();
      this.setState({ kind: 'connecting' });
      this.beginAttempt(silenceDevice, null);
    } else if (!this.connection) {
      this.retry.clear();
      this.beginAttempt(silenceDevice, null);
    }
    return waiter.promise;
  }

  setDeviceSilenced(silenceDevice: boolean): void {
    this.desiredSilence = silenceDevice;
    if (this.stateValue.kind !== 'listening') return;
    const current = this.connection;
    if (!current?.opened || current.silenceDevice === silenceDevice) return;
    this.replaceConnection(current, silenceDevice);
  }

  stop(): void {
    this.retry.reset();
    this.clearSilenceRetry();
    this.established = false;
    this.rejectWaiters(new HostOutputStoppedError());

    const connection = this.connection;
    this.connection = null;
    if (connection) {
      if (connection.previous) this.closeConnectionSocket(connection.previous);
      this.closeConnectionSocket(connection);
    }
    this.cleanupAudio();
    this.setState({ kind: 'idle' });
  }

  setTransportPlaying(playing: boolean): void {
    if (this.transportPlaying === playing) return;
    this.transportPlaying = playing;
    this.updateWakeLock();
  }

  /** Stops output and releases window/document subscriptions owned by this listener. */
  dispose(): void {
    window.removeEventListener('online', this.handleOnline);
    document.removeEventListener('visibilitychange', this.handleVisibilityChange);
    this.stop();
    this.listeners.clear();
  }

  private beginAttempt(silenceDevice: boolean, previous: OutputConnection | null): void {
    this.retry.clear();
    this.clearSilenceRetry();
    const connection: OutputConnection = {
      silenceDevice,
      socket: null,
      previous,
      opened: false,
      replacedBySelf: false,
    };
    this.connection = connection;
    if (this.workletNode) {
      this.openSocket(connection);
    } else {
      this.startAudioSetup(connection);
    }
  }

  private replaceConnection(previous: OutputConnection, silenceDevice: boolean): void {
    this.clearSilenceRetry();
    previous.replacedBySelf = true;
    this.beginAttempt(silenceDevice, previous);
  }

  private isCurrent(connection: OutputConnection): boolean {
    return this.connection === connection;
  }

  private isAudible(connection: OutputConnection): boolean {
    return this.isCurrent(connection) || this.connection?.previous === connection;
  }

  private resumeAudio(): void {
    if (this.stateValue.kind !== 'listening') return;
    const context = this.context;
    if (!context) return;
    void context.resume().catch(logNativeError('resumeAudioContext'));
  }

  private startAudioSetup(connection: OutputConnection): void {
    let context: AudioContext;
    let resume: Promise<void>;
    try {
      context = new AudioContext();
      this.context = context;
      resume = context.resume();
    } catch (error) {
      this.failConnection(connection, error);
      return;
    }
    void this.finishAudioSetup(connection, context, resume);
  }

  private async finishAudioSetup(
    connection: OutputConnection,
    context: AudioContext,
    resume: Promise<void>,
  ): Promise<void> {
    try {
      await resume;
      if (!this.isCurrent(connection)) return;
      await context.audioWorklet.addModule(workletUrl);
      if (!this.isCurrent(connection)) return;
      const node = new AudioWorkletNode(context, PROCESSOR_NAME, {
        numberOfInputs: 0,
        numberOfOutputs: 1,
        outputChannelCount: [2],
      });
      node.port.onmessage = (event: MessageEvent<PlaybackFromWorkletMessage>) => {
        this.handleWorkletMessage(event.data);
      };
      node.connect(context.destination);
      this.workletNode = node;
      this.openSocket(connection);
    } catch (error) {
      if (!this.isCurrent(connection)) return;
      this.failConnection(connection, error);
    }
  }

  private openSocket(connection: OutputConnection): void {
    let socket: WebSocket;
    try {
      socket = new WebSocket(outputUrl(connection.silenceDevice));
      connection.socket = socket;
      socket.binaryType = 'arraybuffer';
    } catch (error) {
      this.failConnection(connection, error);
      return;
    }

    socket.onopen = () => {
      if (!this.isCurrent(connection)) return;
      connection.opened = true;
      const previous = connection.previous;
      connection.previous = null;
      if (previous) this.closeConnectionSocket(previous);
      this.established = true;
      this.retry.reset();
      this.setState({ kind: 'listening' });
      this.resolveWaiters();
      this.resumeAudio();
      if (connection.silenceDevice !== this.desiredSilence) {
        this.replaceConnection(connection, this.desiredSilence);
      }
    };

    socket.onmessage = (event: MessageEvent) => {
      if (!this.isAudible(connection)) return;
      this.handleSocketMessage(connection, event.data);
    };

    socket.onclose = (event: CloseEvent) => {
      if (!this.isCurrent(connection)) return;
      this.handleSocketClose(connection, event);
    };
  }

  private handleSocketMessage(connection: OutputConnection, data: unknown): void {
    if (typeof data === 'string' || !(data instanceof ArrayBuffer)) {
      this.failConnection(connection, new Error('Host output sent an unexpected frame.'));
      return;
    }
    let frame;
    try {
      frame = decodeOutputFrame(data);
    } catch (error) {
      this.failConnection(
        connection,
        error instanceof Error ? error : new Error('Host output sent an unreadable block.'),
      );
      return;
    }
    if (frame.kind === 'keepalive') return;
    if (frame.kind === 'replaced') {
      if (this.isCurrent(connection) && !connection.replacedBySelf) this.handleReplaced();
      return;
    }
    const node = this.workletNode;
    if (!node) {
      this.failConnection(connection, new Error('Host output audio node is unavailable.'));
      return;
    }
    const message: PlaybackToWorkletMessage = {
      type: 'block',
      left: frame.left,
      right: frame.right,
      sampleRate: frame.sampleRate,
      clockGeneration: frame.clockGeneration,
      audioClockSample: frame.audioClockSample,
    };
    node.port.postMessage(message, [frame.left.buffer, frame.right.buffer]);
  }

  private handleSocketClose(connection: OutputConnection, event: CloseEvent): void {
    if (!this.isCurrent(connection)) return;
    const socket = connection.socket;
    connection.socket = null;
    if (socket) {
      socket.onopen = null;
      socket.onmessage = null;
      socket.onclose = null;
    }
    if (event.code === 4001 && !connection.replacedBySelf) {
      this.handleReplaced();
      return;
    }
    this.failConnection(connection, new Error(closeReason(event)));
  }

  private handleReplaced(): void {
    const connection = this.connection;
    this.connection = null;
    if (connection) this.closeConnectionSocket(connection);
    this.retry.clear();
    this.clearSilenceRetry();
    this.established = false;
    this.rejectWaiters(new Error('Another device is listening to the Host.'));
    this.cleanupAudio();
    this.setState({ kind: 'idle' });
  }

  private failConnection(connection: OutputConnection, error: unknown): void {
    if (!this.isCurrent(connection)) return;
    const previous = connection.previous;
    connection.previous = null;
    if (previous?.socket && previous.socket.readyState === SOCKET_OPEN) {
      this.closeConnectionSocket(connection);
      previous.replacedBySelf = false;
      this.connection = previous;
      this.setState({ kind: 'listening' });
      this.scheduleReplacement(previous);
      return;
    }
    if (previous) this.closeConnectionSocket(previous);
    this.clearSilenceRetry();
    this.connection = null;
    this.closeConnectionSocket(connection);

    const initialFailure = !connection.opened && !this.established;
    const message = initialFailure
      ? INITIAL_FAILURE_REASON
      : error instanceof Error && error.message
        ? error.message
        : 'Host output could not connect.';
    const failure = error instanceof Error && !initialFailure ? error : new Error(message);
    this.rejectWaiters(failure);
    if (initialFailure) {
      this.cleanupAudio();
      this.setState({ kind: 'failed', reason: message });
      return;
    }
    this.setState({ kind: 'connecting' });
    this.scheduleRetry();
  }

  private closeConnectionSocket(connection: OutputConnection): void {
    const socket = connection.socket;
    connection.socket = null;
    if (!socket) return;
    socket.onopen = null;
    socket.onmessage = null;
    socket.onclose = null;
    socket.close();
  }

  private scheduleReplacement(previous: OutputConnection): void {
    if (previous.silenceDevice === this.desiredSilence || this.silenceRetry !== null) return;
    this.silenceRetry = setTimeout(() => {
      this.silenceRetry = null;
      if (
        this.connection !== previous ||
        previous.socket?.readyState !== SOCKET_OPEN ||
        previous.silenceDevice === this.desiredSilence
      )
        return;
      this.replaceConnection(previous, this.desiredSilence);
    }, SILENCE_RETRY_MS);
  }

  private clearSilenceRetry(): void {
    if (this.silenceRetry === null) return;
    clearTimeout(this.silenceRetry);
    this.silenceRetry = null;
  }

  private scheduleRetry(): void {
    if (this.stateValue.kind !== 'connecting' || this.connection || this.retry.active) return;
    this.retry.schedule(() => {
      if (this.stateValue.kind !== 'connecting' || this.connection) return;
      this.beginAttempt(this.desiredSilence, null);
    });
  }

  private retryNowIfWaiting(): void {
    if (this.stateValue.kind !== 'connecting' || !this.established || this.connection) return;
    this.retry.clear();
    this.beginAttempt(this.desiredSilence, null);
  }

  private readonly handleOnline = () => {
    this.retryNowIfWaiting();
  };

  private readonly handleVisibilityChange = () => {
    if (document.visibilityState === 'visible') {
      this.retryNowIfWaiting();
      this.resumeAudio();
      this.updateWakeLock();
    } else {
      this.releaseWakeLock();
    }
  };

  private handleWorkletMessage(message: PlaybackFromWorkletMessage): void {
    if (message.type === 'clock') {
      const latency = this.context?.outputLatency;
      this.observer.blockHeard(
        message.clockGeneration,
        message.audioClockSample,
        typeof latency === 'number' && Number.isFinite(latency) ? latency : 0,
      );
      return;
    }
    if (message.type === 'buffered') {
      this.observer.bufferedChanged(message.buffered);
    }
  }

  private resolveWaiters(): void {
    const waiters = this.waiters.splice(0);
    for (const waiter of waiters) waiter.resolve();
  }

  private rejectWaiters(error: unknown): void {
    const waiters = this.waiters.splice(0);
    for (const waiter of waiters) waiter.reject(error);
  }

  private cleanupAudio(): void {
    const node = this.workletNode;
    this.workletNode = null;
    if (node) {
      node.port.onmessage = null;
      node.port.close();
      node.disconnect();
    }
    const context = this.context;
    this.context = null;
    if (context) {
      void context.close().catch(logNativeError('closeAudioContext'));
    }
    this.observer.bufferedChanged(false);
  }

  private setState(next: HostOutputState): void {
    if (sameState(this.stateValue, next)) return;
    this.stateValue = next;
    for (const listener of [...this.listeners]) listener();
    this.updateWakeLock();
  }

  private updateWakeLock(): void {
    if (!this.needsWakeLock()) {
      this.releaseWakeLock();
      return;
    }
    if (this.wakeLock || this.wakeLockRequesting) return;
    const wakeLock = navigator.wakeLock;
    if (!wakeLock) return;
    this.wakeLockRequesting = true;
    void wakeLock.request('screen').then(
      (sentinel) => {
        this.wakeLockRequesting = false;
        if (!this.needsWakeLock()) {
          void sentinel.release().catch(logNativeError('releaseWakeLock'));
          return;
        }
        this.wakeLock = sentinel;
        sentinel.addEventListener('release', () => {
          if (this.wakeLock === sentinel) this.wakeLock = null;
        });
      },
      (error: unknown) => {
        this.wakeLockRequesting = false;
        logNativeError('wakeLock')(error);
      },
    );
  }

  private needsWakeLock(): boolean {
    return (
      this.stateValue.kind === 'listening' &&
      this.transportPlaying &&
      document.visibilityState === 'visible'
    );
  }

  private releaseWakeLock(): void {
    const wakeLock = this.wakeLock;
    if (!wakeLock) return;
    this.wakeLock = null;
    void wakeLock.release().catch(logNativeError('releaseWakeLock'));
  }
}
