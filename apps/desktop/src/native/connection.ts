export interface Deferred<T> {
  readonly promise: Promise<T>;
  resolve(value: T): void;
  reject(error: unknown): void;
}

export function deferred<T>(): Deferred<T> {
  let resolve!: (value: T) => void;
  let reject!: (error: unknown) => void;
  const promise = new Promise<T>((done, fail) => {
    resolve = done;
    reject = fail;
  });
  return { promise, resolve, reject };
}

const RETRY_DELAYS_MS = [1_000, 2_000, 4_000, 8_000, 10_000];

/** Schedules reconnects with growing delays until the timer is reset. */
export class ReconnectTimer {
  private timer: ReturnType<typeof setTimeout> | null = null;
  private index = 0;

  get active(): boolean {
    return this.timer !== null;
  }

  schedule(callback: () => void): void {
    if (this.timer !== null) return;
    const delay = RETRY_DELAYS_MS[Math.min(this.index, RETRY_DELAYS_MS.length - 1)]!;
    this.index += 1;
    this.timer = setTimeout(() => {
      this.timer = null;
      callback();
    }, delay);
  }

  clear(): void {
    if (this.timer === null) return;
    clearTimeout(this.timer);
    this.timer = null;
  }

  reset(): void {
    this.clear();
    this.index = 0;
  }
}

/** Builds a same-origin WebSocket URL for `path`. */
export function webSocketUrl(path: string): URL {
  const url = new URL(path, window.location.href);
  url.protocol = url.protocol === 'https:' ? 'wss:' : 'ws:';
  return url;
}
