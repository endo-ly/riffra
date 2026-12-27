import type {
  ControlCommand,
  ControlCommandResults,
  HostConnectionBootstrap,
  HostConnectionState,
} from '@/model/generated';
import type { HostChannel } from '@/native/channel/host-channel';
import type { HostOutput } from '@/native/output/host-output';

export interface NativeCommandErrorPayload {
  code?: unknown;
  message?: unknown;
  details?: unknown;
}

/** Structured error crossing the Tauri/native command boundary. */
export class NativeCommandError extends Error {
  readonly code: string;
  readonly details: unknown;

  constructor(error: NativeCommandErrorPayload | string | unknown) {
    const payload = typeof error === 'object' && error !== null ? error : undefined;
    const message =
      payload && typeof (payload as NativeCommandErrorPayload).message === 'string'
        ? ((payload as NativeCommandErrorPayload).message as string)
        : typeof error === 'string'
          ? error
          : 'Native command failed';
    super(message);
    this.name = 'NativeCommandError';
    this.code =
      payload && typeof (payload as NativeCommandErrorPayload).code === 'string'
        ? ((payload as NativeCommandErrorPayload).code as string)
        : 'commandFailed';
    this.details = payload ? (payload as NativeCommandErrorPayload).details : undefined;
  }
}

/** Rejection used when a Host-bound response belongs to a previous connection. */
export class HostConnectionChangedError extends Error {
  constructor() {
    super('Host connection changed while the operation was in flight');
    this.name = 'HostConnectionChangedError';
  }
}

/**
 * Whether the Tauri runtime bridge is available. False in the browser preview
 * (Vite dev server without the Tauri shell), true inside the Tauri app. Tauri
 * injects `__TAURI_INTERNALS__` on `window` when the native bridge is live.
 */
export function isNativeRuntime(): boolean {
  return typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;
}

interface LatestWaiter<T> {
  resolve: (value: T) => void;
  reject: (reason?: unknown) => void;
}

interface LatestQueue<T> {
  generation: number;
  pending: ControlCommand | null;
  waiters: LatestWaiter<T>[];
  running: boolean;
  timer: ReturnType<typeof setTimeout> | null;
}

/** The value returned by the Host for one Control Command. */
export type ControlResult<C extends ControlCommand> = ControlCommandResults[C['command'] &
  keyof ControlCommandResults];

/**
 * Thin bridge to the Host through one channel, bound to one connection
 * history. Ordering that affects Session or Runtime correctness is owned by the
 * Rust Core and Runtime Reconciler; the bridge only rejects responses that
 * crossed a Host switch and coalesces high-frequency UI updates.
 */
export class HostBridge {
  private generation = 0;
  private connected = true;
  private readonly latestQueues = new Map<string, LatestQueue<unknown>>();

  private readonly channel: HostChannel;

  constructor(channel: HostChannel) {
    this.channel = channel;
  }

  get atComputer(): boolean {
    return this.channel.atComputer;
  }

  get output(): HostOutput | null {
    return this.channel.output;
  }

  /** Takes a connection state the Host reported, unless it is older than the adopted one. */
  adoptHostConnection(state: HostConnectionState): boolean {
    if (state.generation < this.generation) return false;
    this.generation = state.generation;
    this.connected = state.mode !== 'disconnected';
    return true;
  }

  /** Releases pending coalesced commands and rejects their callers. */
  dispose(): void {
    this.generation += 1;
    this.connected = false;
    const error = new HostConnectionChangedError();
    for (const queue of this.latestQueues.values()) {
      if (queue.timer !== null) clearTimeout(queue.timer);
      queue.timer = null;
      queue.pending = null;
      for (const waiter of queue.waiters.splice(0)) waiter.reject(error);
    }
    this.latestQueues.clear();
  }

  /** Runs a Host operation and rejects a response that crossed a Host switch. */
  async run<T>(operation: (channel: HostChannel) => Promise<T>): Promise<T> {
    if (!this.connected) throw new HostConnectionChangedError();
    const generation = this.generation;
    try {
      const value = await operation(this.channel);
      if (generation !== this.generation) throw new HostConnectionChangedError();
      return value;
    } catch (error) {
      if (generation !== this.generation) throw new HostConnectionChangedError();
      throw error;
    }
  }

  /** Observes a Host connection state without the availability guard. */
  connectionState(): Promise<HostConnectionState> {
    return this.channel.connectionState();
  }

  /** Requests a reconnect without the availability guard. */
  reconnect(): Promise<HostConnectionBootstrap> {
    return this.channel.reconnect();
  }

  /** Subscribes to a Host event through the channel. */
  listen<T>(event: string, callback: (payload: T) => void): Promise<() => void> {
    return this.channel.listen(event, callback);
  }

  /** Runs one Control Command through the connected Host. */
  dispatchControl<C extends ControlCommand>(command: C): Promise<ControlResult<C>> {
    return this.run(async (channel) => (await channel.dispatch(command)) as ControlResult<C>);
  }

  /** Runs the latest of the Control Commands queued under `key`. */
  dispatchLatestControl<C extends ControlCommand>(
    command: C,
    key: string,
  ): Promise<ControlResult<C>> {
    const generation = this.generation;
    const queueKey = `host:${generation}:${key}`;
    let queue = this.latestQueues.get(queueKey) as LatestQueue<ControlResult<C>> | undefined;
    if (!queue) {
      queue = { generation, pending: null, waiters: [], running: false, timer: null };
      this.latestQueues.set(queueKey, queue as LatestQueue<unknown>);
    }
    const target = queue;
    const promise = new Promise<ControlResult<C>>((resolve, reject) => {
      target.pending = command;
      target.waiters.push({ resolve, reject });
    });
    if (!target.running && target.timer === null) {
      target.timer = setTimeout(() => {
        target.timer = null;
        void this.drainLatestQueue(queueKey, target);
      }, 16);
    }
    return promise;
  }

  private async drainLatestQueue<T>(key: string, queue: LatestQueue<T>): Promise<void> {
    queue.running = true;
    try {
      while (queue.pending !== null) {
        const command = queue.pending;
        queue.pending = null;
        const waiters = queue.waiters.splice(0);
        if (queue.generation !== this.generation) {
          const error = new HostConnectionChangedError();
          waiters.forEach(({ reject }) => reject(error));
          continue;
        }
        try {
          const result = (await this.dispatchControl(command)) as T;
          waiters.forEach(({ resolve }) => resolve(result));
        } catch (error) {
          waiters.forEach(({ reject }) => reject(error));
        }
      }
    } finally {
      queue.running = false;
      if (queue.pending === null && queue.waiters.length === 0 && queue.timer === null) {
        this.latestQueues.delete(key);
      }
    }
  }
}

/**
 * Default rejection handler for fire-and-forget NativeApi calls. Logs the error
 * so a production failure does not disappear as an unhandled Promise rejection.
 * Commands that own a richer error surface (audio status, autosave error) keep
 * their own handlers; this is the floor for everything else.
 */
export function logNativeError(label: string): (error: unknown) => void {
  return (error) => {
    console.error(`[native] ${label} failed:`, error);
  };
}
