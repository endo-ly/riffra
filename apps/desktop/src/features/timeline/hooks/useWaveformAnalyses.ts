import { useMemo, useRef } from 'react';
import type { AudioAnalysis, AudioClip, AssetId } from '@/model/generated';
import { useSession, useSessionContext } from '@/session/session-context';
import { useSessionRead } from '@/session/hooks/useSessionRead';

export function useWaveformAnalyses(clips: AudioClip[]) {
  const { api } = useSessionContext();
  const projectId = useSession((state) => state.project.boot?.projectState.activeProjectId ?? '');
  const assetKey = Array.from(new Set(clips.map((clip) => clip.assetId)))
    .sort()
    .join('\u0000');
  const previousAssetKey = useRef<string | null>(null);
  const presence = useRef(0);
  if (previousAssetKey.current !== assetKey) {
    previousAssetKey.current = assetKey;
    presence.current += 1;
  }
  const request = useMemo(
    () =>
      assetKey
        ? {
            key: 'waveform-analyses',
            inputs: [projectId, assetKey, presence.current],
            load: async () => {
              const assetIds = assetKey.split('\u0000') as AssetId[];
              const entries = await Promise.all(
                assetIds.map(async (assetId) => {
                  try {
                    return [assetId, await api.analyzeAsset(assetId)] as const;
                  } catch {
                    return null;
                  }
                }),
              );
              return Object.fromEntries(
                entries.filter(
                  (entry): entry is readonly [AssetId, AudioAnalysis] => entry !== null,
                ),
              );
            },
          }
        : null,
    [api, assetKey, projectId],
  );
  const { data } = useSessionRead(request);
  return data ?? {};
}
