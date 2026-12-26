import { memo, useState } from 'react';
import type { MixBusPatch } from '@/model/generated';
import type { MixBus } from '@/model/generated';
import { MIX_GAIN_DB, MIX_PAN } from '@/model/mix';
import { formatGainDb, formatPan } from '@/model/mix';
import {
  selectBusWork,
  useChannelMixValue,
  useMirror,
  useSessionApi,
  useSessionCommand,
} from '@/session';
import { Icon } from '@/shared/ui/Icon';
import controls from '@/shared/ui/controls.module.css';
import { ValueSlider } from '@/shared/ui/ValueSlider';
import styles from './Mixer.module.css';
import { MixerEffectSlots } from './MixerEffectSlots';
import { BusMixerMeter } from './MixerMeter';

interface Props {
  sessionId: string;
  bus: MixBus;
  automated: boolean;
  selected: boolean;
  missingDeviceIds: readonly string[];
  onSelect: (busId: string) => void;
  onOpenDevices: (busId: string) => void;
  onOpenAutomation: (busId: string) => void;
  onRemove: (busId: string) => void;
  onError: (message: string) => void;
  disabled?: boolean;
}

export const MixerBusChannelStrip = memo(function MixerBusChannelStrip(props: Props) {
  const api = useSessionApi();
  const sessionCommit = useSessionCommand();
  const { bus } = props;
  const busWork = useMirror((mirror) => selectBusWork(mirror, bus.id));
  const [renaming, setRenaming] = useState(false);
  const gain = useChannelMixValue(bus, 'gainDb', props);
  const pan = useChannelMixValue(bus, 'pan', props);
  const commit = async (patch: MixBusPatch) => {
    await sessionCommit(api.updateMixBus(bus.id, patch), { onError: props.onError });
  };
  return (
    <article
      className={`${styles.channel} ${styles.busChannel} ${props.selected ? styles.selected : ''}`}
      aria-label={`${bus.name} mixer channel`}
      onPointerDown={() => props.onSelect(bus.id)}
    >
      <div className={styles.busIdentityRow}>
        {renaming ? (
          <input
            autoFocus
            className={controls.control}
            aria-label="Channel name"
            defaultValue={bus.name}
            onBlur={(e) => {
              const next = e.currentTarget.value.trim();
              if (next && next !== bus.name) void commit({ name: next });
              setRenaming(false);
            }}
            onKeyDown={(e) => {
              if (e.key === 'Enter') {
                const next = e.currentTarget.value.trim();
                if (next && next !== bus.name) void commit({ name: next });
                setRenaming(false);
              }
              if (e.key === 'Escape') setRenaming(false);
            }}
          />
        ) : (
          <button
            type="button"
            className={styles.channelIdentity}
            onClick={() => props.onSelect(bus.id)}
            onDoubleClick={() => setRenaming(true)}
            title={`${bus.name} — double-click to rename`}
          >
            <span className={styles.trackColor} style={{ background: 'var(--color-accent)' }} />
            <strong>{bus.name}</strong>
            <small>{bus.kind.toUpperCase()}</small>
          </button>
        )}
        <button
          type="button"
          className={`${controls.iconButton} ${controls.danger} ${styles.busRemove}`}
          aria-label={`Remove ${bus.name}`}
          title="Remove channel"
          onClick={(e) => {
            e.stopPropagation();
            props.onRemove(bus.id);
          }}
        >
          <Icon name="close" />
        </button>
      </div>
      <MixerEffectSlots
        owner={{ kind: 'bus', id: bus.id }}
        effects={bus.effects}
        missingDeviceIds={props.missingDeviceIds}
        onOpenDevices={() => props.onOpenDevices(bus.id)}
        onError={props.onError}
      />
      <button
        type="button"
        className={`${styles.routeButton}${props.automated ? ` ${styles.autoActive}` : ''}`}
        onClick={() => props.onOpenAutomation(bus.id)}
      >
        <Icon name="curve" /> Automation
      </button>
      <label className={styles.panControl}>
        <span>
          PAN <output>{formatPan(pan.value)}</output>
        </span>
        <ValueSlider
          control={pan}
          range={MIX_PAN}
          fillOrigin={0}
          ariaLabel={`${bus.name} pan`}
          disabled={props.disabled}
        />
      </label>
      <div className={styles.mixControl}>
        <BusMixerMeter busId={bus.id} />
        <label className={styles.faderControl}>
          <span className={styles.faderLabel}>GAIN</span>
          <ValueSlider
            control={gain}
            range={MIX_GAIN_DB}
            fillOrigin={MIX_GAIN_DB.min}
            orientation="vertical"
            ariaLabel={`${bus.name} gain`}
            disabled={props.disabled}
          />
          <output>{formatGainDb(gain.value)}</output>
        </label>
      </div>
      <div className={styles.switches}>
        <button
          type="button"
          aria-label={`${bus.name} mute`}
          aria-pressed={busWork.muted}
          disabled={props.disabled}
          onClick={() => void commit({ muted: !busWork.muted })}
        >
          M
        </button>
        <button
          type="button"
          aria-label={`${bus.name} solo`}
          aria-pressed={busWork.solo}
          disabled={props.disabled}
          onClick={() => void commit({ solo: !busWork.solo })}
        >
          S
        </button>
      </div>
    </article>
  );
});
