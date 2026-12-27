import { resolveTrackColor } from '@/model/track-color';
import type { AutomationLane, Track, TrackId } from '@/model/generated';
import { MIX_GAIN_DB, MIX_PAN } from '@/model/mix';
import { formatGainDb, formatPan } from '@/model/mix';
import {
  selectTrackWork,
  useAtComputer,
  useChannelMixValue,
  useMirror,
  useSessionApi,
  useSessionCommand,
} from '@/session';
import { Icon } from '@/shared/ui/Icon';
import { ValueSlider } from '@/shared/ui/ValueSlider';
import { memo, useState, type CSSProperties } from 'react';
import styles from './Mixer.module.css';
import { MixerEffectSlots } from './MixerEffectSlots';
import { TrackMixerMeter } from './MixerMeter';

interface ChannelSwitch {
  field: 'muted' | 'solo' | 'armed';
  label: string;
  title: string;
}

const MIX_SWITCHES: readonly ChannelSwitch[] = [
  { field: 'muted', label: 'M', title: 'Mute' },
  { field: 'solo', label: 'S', title: 'Solo' },
];
const RECORD_SWITCH: ChannelSwitch = { field: 'armed', label: 'R', title: 'Record arm' };

interface MixerTrackChannelStripProps {
  sessionId: string;
  track: Track;
  trackIndex: number;
  volumeAutomation: AutomationLane | undefined;
  panAutomation: AutomationLane | undefined;
  selected: boolean;
  missingDeviceIds: readonly string[];
  onSelect: (trackId: TrackId) => void;
  onOpenDevices: (trackId: TrackId) => void;
  onOpenAutomation: (trackId: TrackId) => void;
  onOpenRouting: (trackId: TrackId) => void;
  outputName: string;
  sendCount: number;
  onError?: (message: string) => void;
  disabled?: boolean;
}
export const MixerTrackChannelStrip = memo(function MixerTrackChannelStrip(
  props: MixerTrackChannelStripProps,
) {
  const api = useSessionApi();
  const sessionCommit = useSessionCommand();
  const canRecord = useAtComputer();
  const { track } = props;
  const trackWork = useMirror((mirror) => selectTrackWork(mirror, track.id));
  const [pendingSwitch, setPendingSwitch] = useState<ChannelSwitch['field'] | null>(null);
  const gain = useChannelMixValue(track, 'gainDb', {
    sessionId: props.sessionId,
    onError: props.onError,
    disabled: props.disabled,
  });
  const pan = useChannelMixValue(track, 'pan', {
    sessionId: props.sessionId,
    onError: props.onError,
    disabled: props.disabled,
  });
  const color = resolveTrackColor(trackWork.color, props.trackIndex);
  const hasAutomation = Boolean(
    props.volumeAutomation?.points.length || props.panAutomation?.points.length,
  );
  const commitSwitch = async (field: ChannelSwitch['field']) => {
    if (props.disabled || pendingSwitch !== null) return;
    props.onSelect(track.id);
    setPendingSwitch(field);
    try {
      await sessionCommit(api.updateTrack(track.id, { [field]: !trackWork[field] }), {
        onError: props.onError,
      });
    } finally {
      setPendingSwitch(null);
    }
  };
  return (
    <article
      className={`${styles.channel}${props.selected ? ` ${styles.selected}` : ''}`}
      style={{ '--track-color': color } as CSSProperties}
      data-selected={props.selected}
      onPointerDown={() => props.onSelect(track.id)}
      aria-label={`${track.name} mixer channel`}
    >
      <button
        className={styles.channelIdentity}
        type="button"
        onClick={() => props.onSelect(track.id)}
        title={track.name}
      >
        <span className={styles.trackColor} />
        <strong>{track.name}</strong>
        <small>{track.kind === 'instrument' ? 'INSTRUMENT' : 'AUDIO'}</small>
      </button>

      <MixerEffectSlots
        owner={{ kind: 'track', id: track.id }}
        effects={track.effects}
        missingDeviceIds={props.missingDeviceIds}
        onOpenDevices={() => props.onOpenDevices(track.id)}
        onError={props.onError}
        track={track}
      />

      <div className={styles.stripActions}>
        <button
          type="button"
          className={styles.routeButton}
          onClick={() => props.onOpenRouting(track.id)}
          title={`Output: ${props.outputName}, ${props.sendCount} Sends`}
        >
          {props.outputName}
          {props.sendCount > 0 ? ` · ${props.sendCount}` : ''}
        </button>
        <button
          type="button"
          className={`${styles.autoButton}${hasAutomation ? ` ${styles.autoActive}` : ''}`}
          aria-label="Automation"
          title="Open volume automation"
          onClick={() => props.onOpenAutomation(track.id)}
        >
          <Icon name="curve" />
        </button>
      </div>
      <label className={styles.panControl}>
        <span>
          PAN <output>{formatPan(pan.value)}</output>
          {props.panAutomation?.points.length ? <b>AUTO</b> : null}
        </span>
        <ValueSlider
          control={pan}
          range={MIX_PAN}
          fillOrigin={0}
          disabled={props.disabled}
          ariaLabel={`${track.name} pan`}
        />
      </label>

      <div className={styles.mixControl}>
        <TrackMixerMeter trackId={track.id} />

        <label className={styles.faderControl}>
          <span className={styles.faderLabel}>
            {props.volumeAutomation?.points.length ? <b>AUTO</b> : 'GAIN'}
          </span>
          <ValueSlider
            control={gain}
            range={MIX_GAIN_DB}
            fillOrigin={MIX_GAIN_DB.min}
            orientation="vertical"
            disabled={props.disabled}
            ariaLabel={`${track.name} gain`}
          />
          <output>{formatGainDb(gain.value)}</output>
        </label>
      </div>

      <div className={styles.switches} role="group" aria-label={`${track.name} mix switches`}>
        {(canRecord ? [...MIX_SWITCHES, RECORD_SWITCH] : MIX_SWITCHES).map(
          ({ field, label, title }) => {
            const active = pendingSwitch === field ? !trackWork[field] : trackWork[field];
            return (
              <button
                key={field}
                type="button"
                aria-label={`${title} ${track.name}`}
                aria-pressed={active}
                className={active ? styles.switchActive : undefined}
                disabled={props.disabled || pendingSwitch !== null}
                onClick={(event) => {
                  event.stopPropagation();
                  void commitSwitch(field);
                }}
              >
                {label}
              </button>
            );
          },
        )}
      </div>
    </article>
  );
});
