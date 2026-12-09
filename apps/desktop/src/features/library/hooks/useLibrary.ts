import { useCallback, useEffect, useState } from 'react';
import type { LibraryAsset } from '@/model/generated';
import { toAssetId } from '@/model/asset-id';
import { useSession, useSessionContext, useSessionStore } from '@/session/session-context';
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
  const hostGeneration = useSession((state) => state.host.connection.generation);
  const projectId = useSession((state) => state.project.boot?.projectState.activeProjectId ?? null);
  const { searchLibrary, updateLibraryAsset: updateAssetMetadata, previewAsset } = api;
  const [libraryResults, setLibraryResults] = useState<LibraryAsset[]>([]);
  const query = requestedQuery.trim().toLowerCase();

  useEffect(() => {
    setLibraryResults([]);
  }, [hostGeneration, projectId]);

  const updateLibraryAsset = useCallback(
    async (asset: LibraryAsset, tag: string | null, note: string | null) => {
      try {
        const updated = await updateAssetMetadata(asset.id, tag, note);
        setLibraryResults((current) =>
          current.map((asset) => (asset.id === updated.id ? updated : asset)),
        );
      } catch (error) {
        notify.error('Asset could not be updated', { cause: error });
      }
    },
    [updateAssetMetadata],
  );

  const previewLibraryAsset = useCallback(
    async (asset: LibraryAsset) => {
      // The library mixes Canonical Assets (id `asset:…`, kind `audio`) with
      // Read Model entries (recordings/plugins). Only a Canonical Audio Asset has
      // an AssetId `previewAsset` can resolve; recordings are previewed from the
      // Inbox, which carries their Canonical Asset ids directly.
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
  // Imports an external Standard MIDI File as a canonical MIDI Asset through the
  // native dialog, then drives the cross-asset search by the file stem so the
  // freshly imported MIDI shows up in the results without a manual reload.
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
  useEffect(() => {
    if (!query) {
      setLibraryResults([]);
      return;
    }
    let active = true;
    const timer = setTimeout(() => {
      void searchLibrary(query)
        .then((results) => {
          if (active) setLibraryResults(results);
        })
        .catch((error: unknown) => notify.error('Search failed', { cause: error }));
    }, SEARCH_DEBOUNCE_MS);
    return () => {
      active = false;
      clearTimeout(timer);
    };
  }, [hostGeneration, query, searchLibrary]);

  return {
    libraryResults,
    query,
    previewLibraryAsset,
    updateLibraryAsset,
    importMidi,
  };
}
