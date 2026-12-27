import type { HostMirrorState } from './mirror/types';
import type { SessionStore } from './store';

/** Waits until `read` returns a value for the current mirror, or until the signal aborts. */
export function until<T>(
  store: SessionStore,
  read: (mirror: HostMirrorState) => T | undefined,
  signal?: AbortSignal,
): Promise<T | undefined> {
  const initial = read(store.getState().mirror);
  if (initial !== undefined || signal?.aborted) return Promise.resolve(initial);
  return new Promise((resolve) => {
    const finish = (value: T | undefined) => {
      unsubscribe();
      signal?.removeEventListener('abort', onAbort);
      resolve(value);
    };
    const onAbort = () => finish(undefined);
    const unsubscribe = store.subscribe(() => {
      const value = read(store.getState().mirror);
      if (value !== undefined) finish(value);
    });
    signal?.addEventListener('abort', onAbort);
  });
}
