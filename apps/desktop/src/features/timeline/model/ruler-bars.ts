import type { ProjectTimebase } from '@/model/generated';
import { meterSegment } from '@/model/timebase';

export interface RulerBar {
  tick: number;
  bar: number;
  end: number;
  beatTicks: number;
  numerator: number;
}

/** The bars covered by one ruler, split at time-signature changes. */
export function rulerBars(timebase: ProjectTimebase, timelineTicks: number): RulerBar[] {
  const bars: RulerBar[] = [];
  for (let tick = 0; tick < timelineTicks;) {
    const meter = meterSegment(timebase, { tick });
    const length = meter.beatTicks * meter.numerator;
    const nextChange = timebase.timeSignatureChanges.find(
      (change) =>
        change.tick > tick &&
        (change.numerator !== meter.numerator || change.denominator !== meter.denominator),
    );
    const end = Math.min(tick + length, nextChange?.tick ?? Infinity, timelineTicks);
    bars.push({
      tick,
      bar: meter.firstBar + Math.floor((tick - meter.tick) / length),
      end,
      beatTicks: meter.beatTicks,
      numerator: meter.numerator,
    });
    tick = end;
  }
  return bars;
}
