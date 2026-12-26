import { useBusMeter, useMasterMeter, useTrackMeter } from '@/session';
import { dbfs, formatMeterLevel, levelPercent } from '@/features/mixer/model/meter-level';
import type { TrackId } from '@/model/generated';
import styles from './Mixer.module.css';

function meterTone(value: number): string | undefined {
  const db = dbfs(value);
  if (db >= 0) return styles.meterDanger;
  if (db >= -6) return styles.meterWarning;
  return styles.meterNormal;
}

export function TrackMixerMeter({ trackId }: { trackId: TrackId }) {
  return <MeterColumns meter={useTrackMeter(trackId)} label={`${trackId} stereo meter`} />;
}

export function BusMixerMeter({ busId }: { busId: string }) {
  return <MeterColumns meter={useBusMeter(busId)} label={`${busId} stereo meter`} />;
}

export function MasterMixerMeter() {
  return <MeterColumns meter={useMasterMeter()} label="Master stereo meter" mode="peak" />;
}

function MeterColumns({
  meter,
  label,
  mode = 'peak-rms',
}: {
  meter: ReturnType<typeof useTrackMeter>;
  label: string;
  mode?: 'peak' | 'peak-rms';
}) {
  return (
    <div className={styles.meterGroup} aria-label={label} data-unavailable={meter === null}>
      {(['left', 'right'] as const).map((channel) => {
        const peak = channel === 'left' ? (meter?.peakLeft ?? 0) : (meter?.peakRight ?? 0);
        const rms = channel === 'left' ? (meter?.rmsLeft ?? 0) : (meter?.rmsRight ?? 0);
        return (
          <div className={styles.meterColumn} key={channel}>
            <div className={`${styles.meterTrack} ${meterTone(peak)}`}>
              {mode === 'peak-rms' ? (
                <i
                  className={styles.meterRms}
                  style={{ transform: `scaleY(${levelPercent(rms) / 100})` }}
                />
              ) : null}
              <b
                className={styles.meterPeak}
                style={{ transform: `translateY(${-levelPercent(peak)}%)` }}
              />
            </div>
            <span>{channel === 'left' ? 'L' : 'R'}</span>
            <small>{meter === null ? '—' : formatMeterLevel(peak, -60)}</small>
          </div>
        );
      })}
    </div>
  );
}
