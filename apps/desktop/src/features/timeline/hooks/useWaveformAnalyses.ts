import { useEffect, useMemo, useRef, useState } from 'react';
import type { AudioAnalysis, AudioClip, AssetId } from '@/model/generated';
import { useSession, useSessionContext } from '@/session/session-context';
import { useSessionRead } from '@/session/hooks/useSessionRead';

interface AnalysisCache {
  projectId: string;
  entries: Partial<Record<AssetId, AudioAnalysis>>;
}

export function useWaveformAnalyses(clips: AudioClip[]) {
  const { api } = useSessionContext();
  const projectId = useSession((state) => state.project.boot?.projectState.activeProjectId ?? '');
  const assetKey = Array.from(new Set(clips.map((clip) => clip.assetId)))
    .sort()
    .join('\u0000');
  const assetIds = useMemo(
    () => (assetKey ? (assetKey.split('\u0000') as AssetId[]) : []),
    [assetKey],
  );
  const cache = useRef<AnalysisCache>({ projectId, entries: {} });
  if (cache.current.projectId !== projectId) cache.current = { projectId, entries: {} };
  const [attempt, setAttempt] = useState(0);
  useEffect(() => {
    setAttempt(0);
  }, [assetKey, projectId]);

  const request = useMemo(
    () =>
      assetKey
        ? {
            key: 'waveform-analyses',
            inputs: [projectId, assetIds, attempt],
            load: async () => {
              const cached = cache.current.projectId === projectId ? cache.current.entries : {};
              const next: Partial<Record<AssetId, AudioAnalysis>> = {};
              await Promise.all(
                assetIds.map(async (assetId) => {
                  next[assetId] = cached[assetId] ?? (await api.analyzeAsset(assetId));
                }),
              );
              return next as Record<AssetId, AudioAnalysis>;
            },
          }
        : null,
    [api, assetIds, assetKey, attempt, projectId],
  );
  const { data, error } = useSessionRead(request);
  useEffect(() => {
    if (!error || attempt >= 3) return;
    const timer = window.setTimeout(() => setAttempt((value) => value + 1), 1000);
    return () => window.clearTimeout(timer);
  }, [attempt, error]);

  useEffect(() => {
    if (data) cache.current = { projectId, entries: data };
  }, [data, projectId]);

  useEffect(() => {
    const current = cache.current;
    if (current.projectId !== projectId) return;
    const present = new Set(assetIds);
    for (const assetId of Object.keys(current.entries) as AssetId[]) {
      if (!present.has(assetId)) delete current.entries[assetId];
    }
  }, [assetIds, projectId]);

  return useMemo(() => {
    const source = data ?? (cache.current.projectId === projectId ? cache.current.entries : {});
    const visible: Record<string, AudioAnalysis> = {};
    for (const assetId of assetIds) {
      const analysis = source[assetId];
      if (analysis) visible[assetId] = analysis;
    }
    return visible;
  }, [assetIds, data, projectId]);
}
