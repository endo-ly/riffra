import { useEffect, useMemo } from 'react';
import type { VisualSnapshot } from '@riffra/visual-renderer';
import { selectCanonical, useMirror, useSessionApi, useSessionQuery } from '@/session';
import { notify } from '@/shared/notify';

interface VisualSnapshotState {
  snapshot: VisualSnapshot | null;
  loading: boolean;
}

/**
 * Reads the Showcase snapshot for the active Project. The read is shared
 * in-flight through `useSessionQuery` and discarded when Showcase unmounts.
 */
export function useVisualSnapshot(): VisualSnapshotState {
  const api = useSessionApi();
  const sequence = useMirror((mirror) => selectCanonical(mirror)?.sequence ?? 0);
  const request = useMemo(
    () => ({
      key: 'visual-snapshot',
      inputs: [sequence],
      load: () => api.getVisualSnapshot(),
    }),
    [api, sequence],
  );
  const { data, error, loading } = useSessionQuery(request, { keepPrevious: true });

  useEffect(() => {
    if (error) notify.error('Could not load the Showcase view', { cause: error });
  }, [error]);

  return { snapshot: data, loading };
}
