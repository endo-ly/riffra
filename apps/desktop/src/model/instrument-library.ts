import type { InstrumentLibraryItem, Track } from '@/model/generated';

/** The library item of a Track's internal instrument, or none for a VST3 or unmatched source. */
export function currentInstrumentItem(
  track: Track,
  items: readonly InstrumentLibraryItem[],
): InstrumentLibraryItem | null {
  const source = track.instrument?.source;
  if (source?.type !== 'internal') return null;
  const { resource } = source;
  return (
    items.find((item) =>
      resource.type === 'builtInPreset'
        ? item.presetId === resource.presetId
        : item.id === resource.instrumentId,
    ) ?? null
  );
}
