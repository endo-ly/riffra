import { memo, useMemo, type CSSProperties } from 'react';
import { rulerBars } from '@/features/timeline/model/ruler-bars';
import type { ProjectTimebase, TimelineLoopRange } from '@/model/generated';
import styles from './EditScreen.module.css';

interface EditRulerProps {
  timebase: ProjectTimebase;
  songTicks: number;
  labelEveryBars: number;
  loopRange: TimelineLoopRange;
  disabled: boolean;
  onSeek: (tick: number) => void;
}

/** The bar numbers over the lanes; pressing them moves playback there. */
export const EditRuler = memo(function EditRuler({
  timebase,
  songTicks,
  labelEveryBars,
  loopRange,
  disabled,
  onSeek,
}: EditRulerProps) {
  const bars = useMemo(() => rulerBars(timebase, songTicks), [songTicks, timebase]);
  return (
    <>
      <div className={styles.corner} />
      <div className={styles.ruler}>
        <button
          type="button"
          className={styles.bars}
          aria-label="Timeline ruler"
          disabled={disabled}
          onClick={(event) => {
            const bounds = event.currentTarget.getBoundingClientRect();
            onSeek(((event.clientX - bounds.left) / bounds.width) * songTicks);
          }}
        >
          {loopRange.enabled && (
            <span
              className={styles.loopRange}
              style={
                {
                  '--start': loopRange.startTick,
                  '--length': loopRange.endTick - loopRange.startTick,
                } as CSSProperties
              }
            />
          )}
          {bars
            .filter(({ bar }) => (bar - 1) % labelEveryBars === 0)
            .map(({ bar, tick }) => (
              <span
                key={bar}
                className={styles.barNumber}
                style={{ '--start': tick } as CSSProperties}
              >
                {bar}
              </span>
            ))}
        </button>
      </div>
    </>
  );
});
