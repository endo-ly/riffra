import { useEffect, useMemo, useState } from 'react';
import { createPortal } from 'react-dom';
import type { DeviceId, EffectOwner, Track, TrackId } from '@/model/generated';
import { currentInstrumentItem } from '@/model/instrument-library';
import {
  selectCanonical,
  selectSession,
  useMirror,
  useSessionApi,
  useSessionCommand,
  useSessionQuery,
} from '@/session';
import { notify } from '@/shared/notify';
import { Icon } from '@/shared/ui/Icon';
import { instrumentOptionsForTrack } from './model/sound';
import styles from './SoundSheet.module.css';

interface SoundSheetProps {
  trackId: TrackId;
  disabled: boolean;
  onClose: () => void;
}

export function SoundSheet({ trackId, disabled, onClose }: SoundSheetProps) {
  const session = useMirror(selectSession);
  const track = session?.arrangement.tracks.find((item) => item.id === trackId) ?? null;

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === 'Escape') onClose();
    };
    document.addEventListener('keydown', onKeyDown);
    return () => document.removeEventListener('keydown', onKeyDown);
  }, [onClose]);

  if (!track) return null;
  const instrument = track.instrument;
  return createPortal(
    <div
      className={styles.backdrop}
      role="presentation"
      onPointerDown={(event) => {
        if (event.target === event.currentTarget) onClose();
      }}
    >
      <section
        className={styles.sheet}
        role="dialog"
        aria-modal="true"
        aria-label={`Sound for ${track.name}`}
      >
        <header className={styles.header}>
          <h2 className={styles.title}>{track.name}</h2>
          <button
            autoFocus
            type="button"
            className={styles.close}
            aria-label="Close"
            onClick={onClose}
          >
            Close
          </button>
        </header>
        <div className={styles.body}>
          {!instrument ? (
            <p className={styles.empty}>No presets</p>
          ) : instrument.source.type === 'vst3' ? (
            <Vst3Sound
              key={instrument.id}
              trackId={track.id}
              deviceId={instrument.id}
              pluginPath={instrument.source.path}
              parameterValues={instrument.source.parameterValues}
              programIndex={instrument.source.programIndex}
              disabled={disabled}
            />
          ) : (
            <InternalSound key={instrument.id} track={track} disabled={disabled} />
          )}
        </div>
      </section>
    </div>,
    document.body,
  );
}

function Vst3Sound({
  trackId,
  deviceId,
  pluginPath,
  parameterValues,
  programIndex,
  disabled,
}: {
  trackId: TrackId;
  deviceId: DeviceId;
  pluginPath: string;
  parameterValues: number[];
  programIndex?: number;
  disabled: boolean;
}) {
  const api = useSessionApi();
  const commit = useSessionCommand(`sound:${trackId}`);
  const owner = useMemo<EffectOwner>(() => ({ kind: 'track', id: trackId }), [trackId]);
  const stateHash = useMirror((mirror) => selectCanonical(mirror)?.pluginStateHashes?.[deviceId]);
  const parameterRevision = parameterValues.join(',');
  const presetsRequest = useMemo(
    () => ({
      key: `sound-presets:${trackId}:${deviceId}:${pluginPath}`,
      inputs: [deviceId, pluginPath],
      load: () => api.listPluginPresets(owner, deviceId),
    }),
    [api, deviceId, owner, pluginPath, trackId],
  );
  const presets = useSessionQuery(presetsRequest, { keepPrevious: true });
  const currentRequest = useMemo(
    () => ({
      key: `sound-current-preset:${trackId}:${deviceId}:${pluginPath}`,
      inputs: [parameterRevision, stateHash, programIndex ?? null],
      load: () => api.getPluginPreset(owner, deviceId),
    }),
    [api, deviceId, owner, parameterRevision, pluginPath, programIndex, stateHash, trackId],
  );
  const current = useSessionQuery(currentRequest, { keepPrevious: true });
  const [pending, setPending] = useState<number | null>(null);

  if (presets.loading && !presets.data && !presets.error)
    return <p className={styles.status}>Loading…</p>;
  if (presets.error)
    return (
      <p className={styles.error} role="alert">
        {presets.error}
      </p>
    );
  if (!presets.data || presets.data.length === 0) return <p className={styles.empty}>No presets</p>;
  if (current.loading && !current.data && !current.error)
    return <p className={styles.status}>Loading…</p>;
  if (current.error)
    return (
      <p className={styles.error} role="alert">
        {current.error}
      </p>
    );
  const currentIndex = current.data?.index;
  return (
    <ul className={styles.list} aria-label="Presets">
      {presets.data.map((preset) => {
        const active = currentIndex === preset.index;
        return (
          <li key={preset.index}>
            <button
              type="button"
              className={styles.option}
              aria-pressed={active}
              disabled={disabled || pending !== null}
              onClick={() => {
                if (pending !== null) return;
                setPending(preset.index);
                void commit(api.setPluginPreset(owner, deviceId, preset.index), {
                  onError: (message) =>
                    notify.error('Preset could not be changed', { cause: message }),
                }).finally(() => setPending(null));
              }}
            >
              <span>{preset.name}</span>
              {active && <Icon name="check" />}
            </button>
          </li>
        );
      })}
    </ul>
  );
}

function InternalSound({ track, disabled }: { track: Track; disabled: boolean }) {
  const api = useSessionApi();
  const commit = useSessionCommand(`sound:${track.id}`);
  const request = useMemo(
    () => ({
      key: 'sound-instruments',
      inputs: [],
      load: () => api.listInstruments(),
    }),
    [api],
  );
  const query = useSessionQuery(request);
  const [pending, setPending] = useState<string | null>(null);

  if (query.loading) return <p className={styles.status}>Loading…</p>;
  if (query.error)
    return (
      <p className={styles.error} role="alert">
        {query.error}
      </p>
    );
  const instruments = query.data ?? [];
  const options = instrumentOptionsForTrack(track, instruments);
  const current = currentInstrumentItem(track, instruments);
  if (options.length === 0) return <p className={styles.empty}>No presets</p>;
  return (
    <ul className={styles.list} aria-label="Instruments">
      {options.map((item) => {
        const active = current?.id === item.id;
        return (
          <li key={item.id}>
            <button
              type="button"
              className={styles.option}
              aria-pressed={active}
              disabled={disabled || pending !== null}
              onClick={() => {
                if (pending !== null) return;
                setPending(item.id);
                void commit(api.applyInstrument(track.id, item.id), {
                  onError: (message) =>
                    notify.error('Instrument could not be changed', { cause: message }),
                }).finally(() => setPending(null));
              }}
            >
              <span>{item.name}</span>
              {active && <Icon name="check" />}
            </button>
          </li>
        );
      })}
    </ul>
  );
}
