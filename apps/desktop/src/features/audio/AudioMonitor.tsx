import { MASTER_GAIN_DB } from '@/model/mix';
import { useActiveSession, useAudioMeters, useMasterGainValue } from '@/session';
import { Meter } from '@/shared/ui/Meter';
import { ValueSlider } from '@/shared/ui/ValueSlider';
import styles from './AudioMonitor.module.css';

export function AudioMonitor({ disabled }: { disabled?: boolean }) {
  const { session } = useActiveSession();
  const meters = useAudioMeters();
  const master = useMasterGainValue(session, { disabled });

  return (
    <div className={styles.monitor} data-audio-monitor aria-label="Audio monitor">
      <div className={styles.levelMeter} aria-label="Input and output levels">
        <span>In</span>
        <Meter value={meters.inputPeak * 100} />
        <span>Out</span>
        <Meter value={meters.outputPeak * 100} />
      </div>
      <label className={styles.master}>
        <span>Master</span>
        <strong>{master.value.toFixed(1)} dB</strong>
        <ValueSlider
          control={master}
          range={MASTER_GAIN_DB}
          disabled={disabled}
          ariaLabel="Master volume"
        />
      </label>
    </div>
  );
}
