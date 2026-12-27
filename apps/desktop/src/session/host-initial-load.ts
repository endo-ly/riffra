import { shallow } from 'zustand/vanilla/shallow';
import { selectHostReady } from './mirror/selectors';
import type { HostScope } from './mirror/types';
import type { SessionStore } from './store';

const hostInitialLoadDelayMs = 150;

/**
 * Runs `load` once per connected Host, after its first Project is shown.
 * A disconnect cancels a pending load and lets the next connection load again.
 */
export function bindHostInitialLoad(store: SessionStore, load: () => void): () => void {
  let timer: ReturnType<typeof setTimeout> | null = null;
  let loaded: HostScope | null = null;
  const mirror = () => store.getState().mirror;

  const cancel = () => {
    if (timer !== null) clearTimeout(timer);
    timer = null;
  };
  const schedule = () => {
    const { hostScope, projectScope } = mirror();
    if (loaded === hostScope || mirror().bootstrap.kind !== 'ready') return;
    const { generation } = projectScope;
    timer = setTimeout(() => {
      timer = null;
      if (mirror().projectScope.generation !== generation || !selectHostReady(mirror())) return;
      loaded = hostScope;
      load();
    }, hostInitialLoadDelayMs);
  };

  const stopSubscription = store.subscribe(
    ({ mirror: state }) =>
      [
        state.hostScope.hostGeneration,
        state.projectScope.projectId,
        state.projectScope.sessionId,
        selectHostReady(state),
      ] as const,
    ([, , , ready]) => {
      cancel();
      if (!ready) {
        loaded = null;
        return;
      }
      schedule();
    },
    { equalityFn: shallow, fireImmediately: true },
  );

  return () => {
    cancel();
    stopSubscription();
  };
}
