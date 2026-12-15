import { useCallback, useEffect, useMemo, useState } from 'react';
import type { LibraryAsset } from '@/model/generated';
import { toAssetId } from '@/model/asset-id';
import { useSession, useSessionContext, useSessionStore } from '@/session/session-context';
import { useSessionRead } from '@/session/hooks/useSessionRead';
import { openMidiFile } from '@/native/dialog';
import { notify } from '@/shared/notify';

interface UseLibraryOptions {
  query: string;
  onSearchRequested: (query: string) => void;
}

/** Delay between the last keystroke and the search, so typing does not search every prefix. */
const SEARCH_DEBOUNCE_MS = 150;

export function useLibrary({ query: requestedQuery, onSearchRequested }: UseLibraryOptions) {
  const { api } = useSessionContext();
  const store = useSessionStore();
  const setAudio = store.getState().audio.setStatus;
  const projectId = useSession((state) => state.project.boot?.projectState.activeProjectId ?? null);
  const { searchLibrary, updateLibraryAsset: updateAssetMetadata, previewAsset } = api;
  const [debouncedQuery, setDebouncedQuery] = useState('');
  const [edited, setEdited] = useState<Record<string, LibraryAsset>>({});
  const query = requestedQuery.trim().toLowerCase();

  useEffect(() => {
    const timer = setTimeout(() => setDebouncedQuery(query), SEARCH_DEBOUNCE_MS);
    return () => clearTimeout(timer);
  }, [query]);

  useEffect(() => {
    setEdited({});
  }, [projectId, debouncedQuery]);

  const request = useMemo(
    () =>
      debouncedQuery
        ? {
            key: 'library-search',
            inputs: [projectId, debouncedQuery],
            load: () => searchLibrary(debouncedQuery),
          }
        : null,
    [debouncedQuery, projectId, searchLibrary],
  );
  const { data, error } = useSessionRead(request);
  useEffect(() => {
    if (error) notify.error('Search failed', { cause: error });
  }, [error]);

  const libraryResults = useMemo(
    () => (data ?? []).map((asset) => edited[asset.id] ?? asset),
    [data, edited],
  );

  const updateLibraryAsset = useCallback(
    async (asset: LibraryAsset, tag: string | null, note: string | null) => {
      try {
        const updated = await updateAssetMetadata(asset.id, tag, note);
        setEdited((current) => ({ ...current, [updated.id]: updated }));
      } catch (error) {
        notify.error('Asset could not be updated', { cause: error });
      }
    },
    [updateAssetMetadata],
  );

  const previewLibraryAsset = useCallback(
    async (asset: LibraryAsset) => {
      if (asset.kind !== 'audio') return;
      try {
        const next = await previewAsset(toAssetId(asset.id), {});
        setAudio(next);
      } catch (error) {
        notify.error('Preview failed', { cause: error });
      }
    },
    [previewAsset, setAudio],
  );
  const importMidi = useCallback(async () => {
    let selected: string | null;
    try {
      selected = await openMidiFile();
    } catch (error) {
      notify.error('File dialog could not open', { cause: error });
      return;
    }
    if (!selected) return;
    const stem =
      selected
        .split(/[\\/]/)
        .pop()
        ?.replace(/\.(mid|midi)$/i, '') ?? 'midi';
    try {
      await api.importMidiFile(selected);
      onSearchRequested(stem);
    } catch (error) {
      notify.error('MIDI import failed', { cause: error });
    }
  }, [api, onSearchRequested]);

  return {
    libraryResults,
    query,
    previewLibraryAsset,
    updateLibraryAsset,
    importMidi,
  };
}
