import type { InstrumentLibraryItem, Track } from '@/model/generated';

/** The library item of a Track's internal instrument, or none for a VST3 or unmatched source. */
export function currentInstrumentItem(
  track: Track,
  items: readonly InstrumentLibraryItem[],
): InstrumentLibraryItem | null {
  const instrument = track.instrument;
  if (track.kind !== 'instrument' || !instrument || instrument.source.type !== 'internal') {
    return null;
  }
  const resource = instrument.source.resource;
  return (
    items.find((item) =>
      resource.type === 'builtInPreset'
        ? item.presetId === resource.presetId
        : item.id === resource.instrumentId,
    ) ?? null
  );
}

/** The instruments of the same category as the Track's current internal instrument. */
export function instrumentOptionsForTrack(
  track: Track,
  items: readonly InstrumentLibraryItem[],
): InstrumentLibraryItem[] {
  const current = currentInstrumentItem(track, items);
  return current ? items.filter((item) => item.category === current.category) : [];
}
