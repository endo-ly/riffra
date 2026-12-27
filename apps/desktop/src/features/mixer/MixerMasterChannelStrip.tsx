import { MASTER_GAIN_DB } from '@/model/mix';
import type { CreativeSession } from '@/model/generated';
import { useAtComputer, useAudioMeters, useMasterGainValue, useMirror } from '@/session';
import { isOutputOverloadActive } from '@/model/audio-status';
import { formatMeterLevel } from '@/features/mixer/model/meter-level';
import { formatGainDb } from '@/model/mix';
import { ValueSlider } from '@/shared/ui/ValueSlider';
import { Icon } from '@/shared/ui/Icon';
import { useEffect, useRef, useState } from 'react';
import styles from './Mixer.module.css';
import { MixerEffectSlots } from './MixerEffectSlots';
import { MasterMixerMeter } from './MixerMeter';

interface MixerMasterChannelStripProps {
  session: CreativeSession;
  onOpenDevices: () => void;
  onOpenAutomation: () => void;
  onOpenMixdown: () => void;
  onError?: (message: string) => void;
  missingDeviceIds: readonly string[];
  disabled?: boolean;
}

export function MixerMasterChannelStrip(props: MixerMasterChannelStripProps) {
  const atComputer = useAtComputer();
  const meters = useAudioMeters();
  const previousClipCount = useRef<number | null>(null);
  const [clipLatched, setClipLatched] = useState(false);
  useEffect(() => {
    if (!meters.available) {
      previousClipCount.current = null;
      setClipLatched(false);
      return undefined;
    }
    if (previousClipCount.current === null) {
      previousClipCount.current = meters.clippedSamples;
      return undefined;
    }
    if (meters.clippedSamples > previousClipCount.current) {
      setClipLatched(true);
      const timer = window.setTimeout(() => setClipLatched(false), 1_500);
      previousClipCount.current = meters.clippedSamples;
      return () => window.clearTimeout(timer);
    }
    if (meters.clippedSamples < previousClipCount.current) setClipLatched(false);
    previousClipCount.current = meters.clippedSamples;
    return undefined;
  }, [meters.available, meters.clippedSamples]);
  const master = useMasterGainValue(props.session, { disabled: props.disabled });
  const overloaded = useMirror((mirror) => isOutputOverloadActive(mirror.audioStatus));
  const feedbackSuspected = meters.available && meters.feedbackSuspected;
  const safetyWarning = clipLatched || feedbackSuspected || overloaded;

  return (
    <aside className={styles.masterChannel} aria-label="Master mixer channel">
      <div className={styles.masterHeader}>
        <span className={styles.masterBadge}>
          <Icon name="mixer" />
        </span>
        <strong>MASTER</strong>
        <small>STEREO OUTPUT</small>
      </div>

      <div className={styles.masterActions}>
        <MixerEffectSlots
          owner={{ kind: 'master' }}
          effects={props.session.arrangement.mixer.masterEffects}
          missingDeviceIds={props.missingDeviceIds}
          onOpenDevices={props.onOpenDevices}
          onError={props.onError}
        />
        <div className={styles.stripActions}>
          {atComputer && (
            <button type="button" className={styles.mixdownButton} onClick={props.onOpenMixdown}>
              Mixdown…
            </button>
          )}
          <button
            type="button"
            className={styles.autoButton}
            aria-label="Automation"
            title="Open master gain automation"
            onClick={props.onOpenAutomation}
          >
            <Icon name="curve" />
          </button>
        </div>
      </div>
      <div className={styles.masterMixControl}>
        <MasterMixerMeter />

        <label className={styles.masterFader}>
          <span>MASTER GAIN</span>
          <ValueSlider
            control={master}
            range={MASTER_GAIN_DB}
            fillOrigin={MASTER_GAIN_DB.min}
            orientation="vertical"
            disabled={props.disabled}
            ariaLabel="Master mixer gain"
          />
          <output>{formatGainDb(master.value)}</output>
        </label>
      </div>

      <section className={`${styles.safety} ${safetyWarning ? styles.safetyWarning : ''}`}>
        <dl className={styles.diagnostics}>
          <div>
            <dt>PEAK</dt>
            <dd>{meters.available ? `${formatMeterLevel(meters.outputPeak)} dB` : '—'}</dd>
          </div>
        </dl>
        {safetyWarning && (
          <div className={styles.safetyAlerts}>
            {clipLatched && <span>CLIP</span>}
            {feedbackSuspected && <span>FEEDBACK</span>}
            {overloaded && <span>OVERLOAD</span>}
          </div>
        )}
      </section>
    </aside>
  );
}
