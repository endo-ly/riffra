import type { InstrumentLibraryItem, Track } from '@/model/generated';
import { currentInstrumentItem } from '@/model/instrument-library';

/** The instruments of the same category as the Track's current internal instrument. */
export function instrumentOptionsForTrack(
  track: Track,
  items: readonly InstrumentLibraryItem[],
): InstrumentLibraryItem[] {
  const current = currentInstrumentItem(track, items);
  return current ? items.filter((item) => item.category === current.category) : [];
}
