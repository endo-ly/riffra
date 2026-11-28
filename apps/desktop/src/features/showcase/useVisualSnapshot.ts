import { useEffect, useState } from 'react';
import type { VisualSnapshot } from '@riffra/visual-renderer';
import { HostConnectionChangedError } from '@/native/invoke';
import { useSession, useSessionContext } from '@/session/session-context';
import { selectActiveProjectId } from '@/session/selectors';
import { notify } from '@/shared/notify';

interface VisualSnapshotState {
  snapshot: VisualSnapshot | null;
  loading: boolean;
}

interface VisualSnapshotEntry extends VisualSnapshotState {
  key: string;
}

const snapshotCaches = new WeakMap<object, Map<string, VisualSnapshot | null>>();

function cacheFor(api: object): Map<string, VisualSnapshot | null> {
  let cache = snapshotCaches.get(api);
  if (!cache) {
    cache = new Map();
    snapshotCaches.set(api, cache);
  }
  return cache;
}

function cachedEntry(api: object, key: string): VisualSnapshotEntry | null {
  const cache = cacheFor(api);
  if (!cache.has(key)) return null;
  return { key, snapshot: cache.get(key) ?? null, loading: false };
}

/**
 * Reads the Showcase snapshot for the active Project, caching per canonical
 * sequence so switching between Edit and Showcase is instantaneous when no
 * edits occurred.
 */
export function useVisualSnapshot(): VisualSnapshotState {
  const { api } = useSessionContext();
  const hostGeneration = useSession((state) => state.host.connection.generation);
  const activeProjectId = useSession(selectActiveProjectId);
  const sequence = useSession((state) => state.project.boot?.canonical.sequence ?? 0);
  const cacheKey = `${hostGeneration}:${activeProjectId ?? ''}:${sequence}`;

  const [state, setState] = useState<VisualSnapshotEntry>(
    () =>
      cachedEntry(api, cacheKey) ?? {
        key: cacheKey,
        snapshot: null,
        loading: true,
      },
  );

  useEffect(() => {
    const cached = cachedEntry(api, cacheKey);
    if (cached) {
      setState(cached);
      return;
    }

    let cancelled = false;
    setState({ key: cacheKey, snapshot: null, loading: true });
    void api.getVisualSnapshot().then(
      (snapshot) => {
        if (cancelled) return;
        const cache = cacheFor(api);
        cache.clear();
        cache.set(cacheKey, snapshot);
        setState({ key: cacheKey, snapshot, loading: false });
      },
      (error: unknown) => {
        if (cancelled) return;
        setState({ key: cacheKey, snapshot: null, loading: false });
        if (!(error instanceof HostConnectionChangedError))
          notify.error('Could not load the Showcase view', { cause: error });
      },
    );
    return () => {
      cancelled = true;
    };
  }, [api, cacheKey]);

  return state.key === cacheKey ? state : { snapshot: null, loading: true };
}
