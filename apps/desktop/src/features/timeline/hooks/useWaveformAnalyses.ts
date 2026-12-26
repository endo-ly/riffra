import { useEffect, useMemo, useRef, useState } from 'react';
import type { AudioAnalysis, AudioClip, AssetId } from '@/model/generated';
import { selectActiveProjectId, useMirror, useSessionApi, useSessionQuery } from '@/session';
import { asAssetId, typedKeys } from '@/model/ids';

interface AnalysisCache {
  projectId: string;
  entries: Partial<Record<AssetId, AudioAnalysis>>;
}

const MAX_CONCURRENT_ANALYSES = 4;

export function useWaveformAnalyses(clips: AudioClip[]) {
  const api = useSessionApi();
  const projectId = useMirror((mirror) => selectActiveProjectId(mirror) ?? '');
  const assetKey = useMemo(
    () =>
      Array.from(new Set(clips.map((clip) => clip.assetId)))
        .sort()
        .join('\u0000'),
    [clips],
  );
  const assetIds = useMemo(
    () => (assetKey ? assetKey.split('\u0000').map(asAssetId) : []),
    [assetKey],
  );
  const cache = useRef<AnalysisCache>({ projectId, entries: {} });
  if (cache.current.projectId !== projectId) cache.current = { projectId, entries: {} };
  const [attempt, setAttempt] = useState(0);
  useEffect(() => {
    setAttempt(0);
  }, [assetKey, projectId]);

  const analysis = useMemo(() => {
    if (!assetKey) return null;
    const demand = { active: true };
    const load = async () => {
      const cached = cache.current.projectId === projectId ? cache.current.entries : {};
      const next: Partial<Record<AssetId, AudioAnalysis>> = {};
      const waiting = assetIds.values();
      const analyzeWaiting = async () => {
        for (const assetId of waiting) {
          if (!demand.active) throw new Error('waveform analysis is no longer needed');
          next[assetId] = cached[assetId] ?? (await api.analyzeAsset(assetId));
        }
      };
      await Promise.all(Array.from({ length: MAX_CONCURRENT_ANALYSES }, analyzeWaiting));
      return next as Record<AssetId, AudioAnalysis>;
    };
    return {
      demand,
      request: { key: 'waveform-analyses', inputs: [projectId, assetIds, attempt], load },
    };
  }, [api, assetIds, assetKey, attempt, projectId]);
  useEffect(() => {
    if (!analysis) return;
    const { demand } = analysis;
    demand.active = true;
    return () => {
      demand.active = false;
    };
  }, [analysis]);
  const { data, error } = useSessionQuery(analysis?.request ?? null);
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
    for (const assetId of typedKeys<AssetId>(current.entries)) {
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
