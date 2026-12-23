import { useEffect, useMemo, useRef, useState } from 'react';
import type {
  DeviceId,
  ArrangementMutationResult,
  DeviceInspection,
  EffectOwner,
  DeviceParameterInfo,
  PluginPresetInfo,
} from '@/model/generated';
import { useMirror, useSessionApi, useSessionCommand, useSessionQuery } from '@/session';
import { useStableEffectOwner } from './useStableEffectOwner';

interface DeviceDetails {
  inspection: DeviceInspection;
  parameters: DeviceParameterInfo[];
  presets: PluginPresetInfo[];
  currentPreset: PluginPresetInfo | null;
}

export function useDeviceDetails(
  requestedOwner: EffectOwner,
  deviceId: DeviceId,
  pluginPath: string,
  parameterValues: number[],
  stateHash: string | undefined,
) {
  const api = useSessionApi();
  const sessionCommit = useSessionCommand(JSON.stringify([requestedOwner, deviceId, pluginPath]));
  const projectScope = useMirror((mirror) => mirror.projectScope);
  const owner = useStableEffectOwner(requestedOwner);
  const targetGeneration = useRef(0);
  const parameterRevision = parameterValues.join(',');
  const [error, setError] = useState<string | null>(null);
  const [refresh, setRefresh] = useState(0);
  const [saving, setSaving] = useState(false);

  useEffect(() => {
    targetGeneration.current += 1;
    setError(null);
    setSaving(false);
    return () => {
      targetGeneration.current += 1;
    };
  }, [api, owner, deviceId, pluginPath, projectScope]);

  const key = JSON.stringify([owner, deviceId, pluginPath]);
  const metadataRequest = useMemo(
    () => ({
      key: `device-metadata:${key}`,
      inputs: [stateHash, refresh],
      load: async () => {
        const inspection = await api.inspectDevice(owner, deviceId);
        const presets = inspection.capabilities.presets
          ? await api.listPluginPresets(owner, deviceId)
          : [];
        return { inspection, presets };
      },
    }),
    [api, owner, deviceId, key, stateHash, refresh],
  );
  const metadata = useSessionQuery(metadataRequest, { keepPrevious: true });
  const metadataData = metadata.data;
  const valuesRequest = useMemo(
    () =>
      metadataData
        ? {
            key: `device-values:${key}`,
            inputs: [metadataData, parameterRevision, stateHash, refresh],
            load: async () => {
              const capabilities = metadataData.inspection.capabilities;
              const [parameters, currentPreset] = await Promise.all([
                capabilities.parameters ? api.listDeviceParameters(owner, deviceId) : [],
                capabilities.presets ? api.getPluginPreset(owner, deviceId) : null,
              ]);
              return { parameters, currentPreset };
            },
          }
        : null,
    [api, owner, deviceId, key, metadataData, parameterRevision, stateHash, refresh],
  );
  const values = useSessionQuery(valuesRequest, { keepPrevious: true, enabled: !metadata.loading });
  const details: DeviceDetails | null =
    metadata.data && values.data ? { ...metadata.data, ...values.data } : null;
  const loading = metadata.loading || values.loading;

  const mutate = async (
    operation: () => Promise<ArrangementMutationResult>,
    refreshMetadata = false,
  ) => {
    const target = targetGeneration.current;
    setSaving(true);
    setError(null);
    try {
      const result = await sessionCommit(operation(), {
        onError: setError,
      });
      if (!result) return false;
      if (refreshMetadata) setRefresh((value) => value + 1);
      return true;
    } finally {
      if (targetGeneration.current === target) setSaving(false);
    }
  };
  return {
    details,
    loading,
    error: error ?? metadata.error ?? values.error,
    saving,
    mutate,
  };
}
