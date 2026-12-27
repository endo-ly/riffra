import type { ProjectTimebase } from '@/model/generated';
import { ticksToSeconds } from '@/model/timebase';

/** Formats a position as whole minutes and seconds, e.g. `3:07`. */
export function formatMinutes(tick: number, timebase: ProjectTimebase): string {
  const seconds = Math.floor(ticksToSeconds(Math.max(0, tick), timebase));
  return `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, '0')}`;
}
