import { useEffect, useMemo, useRef } from 'react';
import { shallow } from 'zustand/shallow';
import type { TrackId } from '@/model/generated';

/** Keeps the identity of each Track's value while its contents stay the same. */
export function useStableByTrack<T>(values: ReadonlyMap<TrackId, T>): ReadonlyMap<TrackId, T> {
  const previous = useRef(values);
  const stable = useMemo(
    () =>
      new Map(
        [...values].map(([trackId, value]) => {
          const held = previous.current.get(trackId);
          return [trackId, held !== undefined && shallow(held, value) ? held : value];
        }),
      ),
    [values],
  );
  useEffect(() => {
    previous.current = stable;
  }, [stable]);
  return stable;
}
