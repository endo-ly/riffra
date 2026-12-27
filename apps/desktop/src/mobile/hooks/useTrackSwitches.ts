import { useRef } from 'react';
import type { TrackId } from '@/model/generated';
import { selectTrackWork, useMirror, useSessionApi, useSessionCommand } from '@/session';

/** The Mute and Solo of one track. A press while the last one is still sent is ignored. */
export function useTrackSwitches(trackId: TrackId) {
  const api = useSessionApi();
  const commit = useSessionCommand(`switches:${trackId}`);
  const muted = useMirror((mirror) => selectTrackWork(mirror, trackId).muted);
  const solo = useMirror((mirror) => selectTrackWork(mirror, trackId).solo);
  const pending = useRef(false);
  const update = (patch: { muted: boolean } | { solo: boolean }) => {
    if (pending.current) return;
    pending.current = true;
    void commit(api.updateTrack(trackId, patch)).finally(() => {
      pending.current = false;
    });
  };
  return {
    muted,
    solo,
    toggleMuted: () => update({ muted: !muted }),
    toggleSolo: () => update({ solo: !solo }),
  };
}
