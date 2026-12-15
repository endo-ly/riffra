import { useEffect, useMemo } from 'react';
import type { VisualSnapshot } from '@riffra/visual-renderer';
import { useSession, useSessionContext } from '@/session/session-context';
import { useSessionRead } from '@/session/hooks/useSessionRead';
import { notify } from '@/shared/notify';

interface VisualSnapshotState {
  snapshot: VisualSnapshot | null;
  loading: boolean;
}

/**
 * Reads the Showcase snapshot for the active Project. The read is shared
 * in-flight through `useSessionRead` and discarded when Showcase unmounts.
 */
export function useVisualSnapshot(): VisualSnapshotState {
  const { api } = useSessionContext();
  const sequence = useSession((state) => state.project.boot?.canonical.sequence ?? 0);
  const request = useMemo(
    () => ({
      key: 'visual-snapshot',
      inputs: [sequence],
      load: () => api.getVisualSnapshot(),
    }),
    [api, sequence],
  );
  const { data, error, loading } = useSessionRead(request, { keepPrevious: true });

  useEffect(() => {
    if (error) notify.error('Could not load the Showcase view', { cause: error });
  }, [error]);

  return { snapshot: data, loading };
}
