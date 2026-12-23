import { useMemo } from 'react';
import type { TrackId } from '@/model/generated';
import { useMirror, useSessionContext } from '../session-context';
import { selectTrack } from '../mirror/selectors';
import { useSessionQuery } from './useSessionQuery';

export function useInstrumentMidiInspection(trackId: TrackId | null) {
  const { api } = useSessionContext();
  const instrument = useMirror((mirror) => selectTrack(mirror, trackId)?.instrument);
  const clips = useMirror((mirror) =>
    trackId ? mirror.readModel?.clipsByTrack.get(trackId)?.midi : undefined,
  );
  const instrumentId = instrument?.id;
  const settings = instrument?.midi;
  const request = useMemo(
    () =>
      trackId
        ? {
            key: `instrument-midi:${trackId}`,
            inputs: [instrumentId, settings, clips],
            load: () => api.getInstrumentMidiSettings(trackId),
          }
        : null,
    [api, trackId, instrumentId, settings, clips],
  );
  const { data: inspection, error } = useSessionQuery(request);
  return { inspection, error };
}
