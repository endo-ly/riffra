import type { CSSProperties } from 'react';
import type { Track } from '@/model/generated';
import { formatGainDb, MIX_GAIN_DB } from '@/model/mix';
import { useActiveSession, useChannelMixValue } from '@/session';
import { useEditable } from '../hooks/useEditable';
import { useTrackSwitches } from '../hooks/useTrackSwitches';
import { SheetRow } from '../ui/SheetRow';
import { Slider } from '../ui/Slider';
import styles from './sheets.module.css';

const GAIN_SPAN = MIX_GAIN_DB.max - MIX_GAIN_DB.min;
const toPosition = (gainDb: number) => (gainDb - MIX_GAIN_DB.min) / GAIN_SPAN;
const toGainDb = (position: number) => {
  const steps = Math.round((position * GAIN_SPAN) / MIX_GAIN_DB.step);
  return Number((MIX_GAIN_DB.min + steps * MIX_GAIN_DB.step).toFixed(1));
};

export function TrackSheet({ track, onOpenSound }: { track: Track; onOpenSound: () => void }) {
  const editable = useEditable();
  const sessionId = useActiveSession((active) => active.session.sessionId);
  const gain = useChannelMixValue(track, 'gainDb', { sessionId, disabled: !editable });
  const { muted, solo, toggleMuted, toggleSolo } = useTrackSwitches(track.id);

  return (
    <>
      <div className={styles.volume}>
        <span>Volume</span>
        <Slider
          aria-label={`${track.name} volume`}
          aria-valuenow={gain.value}
          aria-valuetext={formatGainDb(gain.value)}
          className={styles.volumeSlider}
          style={{ '--position': toPosition(gain.value) } as CSSProperties}
          touch="grab"
          step={1 / GAIN_SPAN}
          disabled={!editable}
          getPosition={() => toPosition(gain.value)}
          onBegin={gain.begin}
          onSlide={(position) => gain.change(toGainDb(position))}
          onEnd={(position) => void gain.commit(toGainDb(position))}
          onCancel={gain.cancel}
        />
        <output>{formatGainDb(gain.value)}</output>
      </div>
      <div className={styles.actions}>
        <button type="button" aria-pressed={muted} disabled={!editable} onClick={toggleMuted}>
          Mute
        </button>
        <button
          type="button"
          data-tone="accent"
          aria-pressed={solo}
          disabled={!editable}
          onClick={toggleSolo}
        >
          Solo
        </button>
      </div>
      {track.instrument && (
        <SheetRow label="Sound" value={track.instrument.name} mark="opens" onClick={onOpenSound} />
      )}
    </>
  );
}
