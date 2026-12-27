import { useState } from 'react';
import type { CreativeSession, MixBus, Track, TrackId } from '@/model/generated';
import { MASTER_GAIN_DB, MIX_GAIN_DB, formatGainDb } from '@/model/mix';
import {
  selectBusWork,
  selectSession,
  selectTrackWork,
  useChannelMixValue,
  useMasterGainValue,
  useMirror,
  useSessionApi,
  useSessionCommand,
} from '@/session';
import { ValueSlider } from '@/shared/ui/ValueSlider';
import { SoundSheet } from './SoundSheet';
import styles from './MixScreen.module.css';

type MixChannel =
  | { readonly type: 'track'; readonly track: Track }
  | { readonly type: 'bus'; readonly bus: MixBus };

function MixRow({
  channel,
  sessionId,
  disabled,
  onOpenSound,
}: {
  channel: MixChannel;
  sessionId: string;
  disabled: boolean;
  onOpenSound?: () => void;
}) {
  const api = useSessionApi();
  const target = channel.type === 'track' ? channel.track : channel.bus;
  const commit = useSessionCommand(`mix:${target.id}`);
  const work = useMirror((mirror) =>
    channel.type === 'track'
      ? selectTrackWork(mirror, channel.track.id)
      : selectBusWork(mirror, channel.bus.id),
  );
  const gain = useChannelMixValue(target, 'gainDb', {
    sessionId,
    disabled,
    preview: false,
  });
  const [pending, setPending] = useState<'muted' | 'solo' | null>(null);
  const toggle = async (field: 'muted' | 'solo') => {
    if (disabled || pending !== null) return;
    setPending(field);
    try {
      const patch = field === 'muted' ? { muted: !work.muted } : { solo: !work.solo };
      await commit(
        channel.type === 'track'
          ? api.updateTrack(channel.track.id, patch)
          : api.updateMixBus(channel.bus.id, patch),
      );
    } finally {
      setPending(null);
    }
  };
  return (
    <article className={styles.row} aria-label={`${target.name} mix`}>
      {channel.type === 'track' && channel.track.kind === 'instrument' ? (
        <button
          type="button"
          className={styles.nameButton}
          disabled={disabled}
          onClick={onOpenSound}
        >
          {target.name}
        </button>
      ) : (
        <span className={styles.name}>{target.name}</span>
      )}
      <div className={styles.switches}>
        <button
          type="button"
          className={styles.switch}
          aria-label={`Mute ${target.name}`}
          aria-pressed={work.muted}
          disabled={disabled || pending !== null}
          onClick={() => void toggle('muted')}
        >
          M
        </button>
        <button
          type="button"
          className={styles.switch}
          aria-label={`Solo ${target.name}`}
          aria-pressed={work.solo}
          disabled={disabled || pending !== null}
          onClick={() => void toggle('solo')}
        >
          S
        </button>
      </div>
      <label className={styles.volume}>
        <ValueSlider
          control={gain}
          range={MIX_GAIN_DB}
          ariaLabel={`${target.name} volume`}
          disabled={disabled}
          className={styles.range}
        />
        <output className={styles.value}>{formatGainDb(gain.value)}</output>
      </label>
    </article>
  );
}

function MasterMixRow({ session, disabled }: { session: CreativeSession; disabled: boolean }) {
  const master = useMasterGainValue(session, { disabled, preview: false });
  return (
    <article className={styles.row} aria-label="Master mix">
      <span className={styles.name}>Master</span>
      <label className={styles.volume}>
        <ValueSlider
          control={master}
          range={MASTER_GAIN_DB}
          ariaLabel="Master volume"
          disabled={disabled}
          className={styles.range}
        />
        <output className={styles.value}>{formatGainDb(master.value)}</output>
      </label>
    </article>
  );
}

export function MixScreen({ disabled }: { disabled: boolean }) {
  const session = useMirror(selectSession);
  const [soundTrackId, setSoundTrackId] = useState<TrackId | null>(null);
  if (!session) return null;
  const { tracks, mixer } = session.arrangement;
  return (
    <section className={styles.screen} aria-label="Mix">
      {tracks.map((track) => (
        <MixRow
          key={track.id}
          channel={{ type: 'track', track }}
          sessionId={session.sessionId}
          disabled={disabled}
          onOpenSound={() => setSoundTrackId(track.id)}
        />
      ))}
      {mixer.buses.map((bus) => (
        <MixRow
          key={bus.id}
          channel={{ type: 'bus', bus }}
          sessionId={session.sessionId}
          disabled={disabled}
        />
      ))}
      <MasterMixRow session={session} disabled={disabled} />
      {soundTrackId !== null && (
        <SoundSheet
          trackId={soundTrackId}
          disabled={disabled}
          onClose={() => setSoundTrackId(null)}
        />
      )}
    </section>
  );
}
