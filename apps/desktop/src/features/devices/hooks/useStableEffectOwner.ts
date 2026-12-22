import { useMemo } from 'react';
import type { EffectOwner } from '@/model/generated';

/** Keeps one identity per owner, so work keyed on it restarts only when the target changes. */
export function useStableEffectOwner(owner: EffectOwner): EffectOwner {
  const trackId = owner.kind === 'track' ? owner.id : null;
  const busId = owner.kind === 'bus' ? owner.id : null;
  return useMemo<EffectOwner>(() => {
    if (trackId !== null) return { kind: 'track', id: trackId };
    if (busId !== null) return { kind: 'bus', id: busId };
    return { kind: 'master' };
  }, [trackId, busId]);
}
