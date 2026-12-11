import { useSessionCommand } from '@/session/hooks/useSessionCommand';
import { useSessionRead } from '@/session/hooks/useSessionRead';
import { useCallback, useMemo, useState } from 'react';
import type {
  ArrangementMutationResult,
  DeviceInspection,
  DeviceParameterInfo,
  EffectOwner,
} from '@/model/generated';
import { useSessionContext } from '@/session/session-context';

interface NativeEffectDetails {
  inspection: DeviceInspection;
  /** Catalog parameters in index order. */
  parameters: DeviceParameterInfo[];
}

interface NativeEffectDetailsResult {
  details: NativeEffectDetails | null;
  loading: boolean;
  error: string | null;
  saving: boolean;
  /** Commits one edit and reports whether the Host accepted it. */
  mutate: (operation: () => Promise<ArrangementMutationResult>) => Promise<boolean>;
}

/**
 * Reads the capabilities and catalog parameters of one native effect.
 *
 * Native effects answer from the Rust catalog, so the read also refreshes when
 * the committed parameter map changes.
 */
export function useNativeEffectDetails(
  owner: EffectOwner,
  deviceId: string,
  revision: string,
): NativeEffectDetailsResult {
  const { api } = useSessionContext();
  const sessionCommit = useSessionCommand(JSON.stringify([owner, deviceId]));
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const request = useMemo(
    () => ({
      key: `native-effect-details:${JSON.stringify([owner, deviceId])}`,
      inputs: [revision],
      load: async () => {
        const [inspection, parameters] = await Promise.all([
          api.inspectDevice(owner, deviceId),
          api.listDeviceParameters(owner, deviceId),
        ]);
        return { inspection, parameters };
      },
    }),
    [api, owner, deviceId, revision],
  );
  const read = useSessionRead(request, { keepPrevious: true });
  const mutate = useCallback(
    async (operation: () => Promise<ArrangementMutationResult>) => {
      setSaving(true);
      setError(null);
      try {
        return (await sessionCommit(operation(), { onError: setError })) !== null;
      } finally {
        setSaving(false);
      }
    },
    [sessionCommit],
  );
  return {
    details: read.data,
    loading: read.loading,
    error: error ?? read.error,
    saving,
    mutate,
  };
}
