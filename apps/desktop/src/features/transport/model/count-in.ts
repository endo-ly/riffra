import type { ProjectTimebase } from '@/model/generated';
import { initialTimeSignature } from '@/model/timebase';

export function describeCountIn(beats: number, timebase: ProjectTimebase): string {
  if (!beats) return 'Off';
  const beatsPerBar = initialTimeSignature(timebase).numerator;
  if (beats >= beatsPerBar * 2) return '2 Bars';
  if (beats >= beatsPerBar) return '1 Bar';
  return String(beats);
}

export function countInBadge(beats: number, timebase: ProjectTimebase): string {
  const beatsPerBar = initialTimeSignature(timebase).numerator;
  return beats % beatsPerBar === 0 ? String(beats / beatsPerBar) : `${beats}b`;
}

export function nextCountInBeats(current: number, timebase: ProjectTimebase): number {
  const beatsPerBar = initialTimeSignature(timebase).numerator;
  if (current === 0) return beatsPerBar;
  if (current < beatsPerBar * 2) return beatsPerBar * 2;
  return 0;
}
