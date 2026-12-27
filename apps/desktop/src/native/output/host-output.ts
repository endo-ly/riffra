export type HostOutputState =
  | { readonly kind: 'idle' }
  | { readonly kind: 'connecting' }
  | { readonly kind: 'listening' }
  | { readonly kind: 'failed'; readonly reason: string };

/** The Host's sound played on this device. */
export interface HostOutput {
  readonly state: HostOutputState;
  subscribe(listener: () => void): () => void;
  /**
   * Must be called synchronously from a user gesture. Resolves once the Host
   * sends its output here; rejects when it cannot. Does nothing while listening.
   */
  start(silenceDevice: boolean): Promise<void>;
  setDeviceSilenced(silenceDevice: boolean): void;
  stop(): void;
}

/** Rejection of a pending start because the listener stopped the connection. */
export class HostOutputStoppedError extends Error {
  constructor() {
    super('Host output was stopped.');
    this.name = 'HostOutputStoppedError';
  }
}
