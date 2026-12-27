import type { InstrumentLibraryItem, Track } from '@/model/generated';
import { currentInstrumentItem } from '@/model/instrument-library';

export interface SoundChoices {
  readonly currentId: string | null;
  readonly items: readonly InstrumentLibraryItem[];
}

/** The built-in sounds a track can change to: those of its sound's category. */
export function soundChoices(track: Track, items: readonly InstrumentLibraryItem[]): SoundChoices {
  const current = currentInstrumentItem(track, items);
  return {
    currentId: current?.id ?? null,
    items: current ? items.filter((item) => item.category === current.category) : [],
  };
}
