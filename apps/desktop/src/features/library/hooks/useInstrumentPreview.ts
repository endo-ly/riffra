import { useCallback, useEffect, useRef, useState } from 'react';
import type { InstrumentLibraryItem } from '@/model/generated';
import { logNativeError } from '@/native/invoke';
import { notify } from '@/shared/notify';
import { selectBoot, useMirror, useSessionActions, useSessionApi } from '@/session';

export function useInstrumentPreview() {
  const api = useSessionApi();
  const { withListening } = useSessionActions().listening;
  const hostGeneration = useMirror((mirror) => mirror.hostScope.hostGeneration);
  const safeMode = useMirror((mirror) => selectBoot(mirror)?.safeMode ?? false);
  const [previewingId, setPreviewingId] = useState<string | null>(null);
  const [previewPendingId, setPreviewPendingId] = useState<string | null>(null);
  const nativePreviewing = useRef(false);
  const pending = useRef<string | null>(null);
  const request = useRef(0);
  const instrumentPreviewing = useMirror((mirror) => mirror.audioStatus.instrumentPreviewing);
  useEffect(() => {
    request.current += 1;
    pending.current = null;
    nativePreviewing.current = false;
    setPreviewingId(null);
    setPreviewPendingId(null);
  }, [hostGeneration]);
  useEffect(() => {
    if (instrumentPreviewing) {
      nativePreviewing.current = true;
      return;
    }
    if (!nativePreviewing.current) return;
    nativePreviewing.current = false;
    if (pending.current === null) setPreviewingId(null);
  }, [instrumentPreviewing]);
  const preview = useCallback(
    async (item: InstrumentLibraryItem) => {
      if (safeMode || item.preview === null || pending.current !== null) return;
      const id = ++request.current;
      pending.current = item.id;
      setPreviewPendingId(item.id);
      const stopping = previewingId === item.id;
      try {
        const status = await (stopping
          ? api.stopInstrumentPreview()
          : withListening(() => api.previewInstrument(item.id)));
        if (!status || request.current !== id) return;
        nativePreviewing.current = status.instrumentPreviewing;
        setPreviewingId(status.instrumentPreviewing ? item.id : null);
      } catch (cause) {
        if (request.current !== id) return;
        if (stopping) {
          logNativeError('stopInstrumentPreview')(cause);
        } else {
          if (!nativePreviewing.current) setPreviewingId(null);
          notify.error('Preview failed', { cause });
        }
      } finally {
        if (request.current === id) {
          pending.current = null;
          setPreviewPendingId(null);
        }
      }
    },
    [api, previewingId, safeMode, withListening],
  );
  return { previewingId, previewPendingId, preview };
}
