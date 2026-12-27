import { useMemo, useState } from 'react';
import type {
  ArrangementMutationResult,
  EffectOwner,
  Track,
  TrackInstrument,
} from '@/model/generated';
import {
  selectCanonical,
  useMirror,
  useSessionApi,
  useSessionCommand,
  useSessionQuery,
} from '@/session';
import { notify } from '@/shared/notify';
import { InlineMessage } from '@/shared/ui/message/InlineMessage';
import { Spinner } from '@/shared/ui/Spinner';
import { useEditable } from '../hooks/useEditable';
import { soundChoices } from '../model/sound';
import { SheetRow } from '../ui/SheetRow';
import styles from './sheets.module.css';

/** The sounds the track's instrument can change to. */
export function SoundSheet({ track }: { track: Track }) {
  const { instrument } = track;
  if (!instrument) return null;
  return instrument.source.type === 'vst3' ? (
    <PluginSounds key={instrument.id} track={track} instrument={instrument} />
  ) : (
    <BuiltInSounds track={track} />
  );
}

function PluginSounds({ track, instrument }: { track: Track; instrument: TrackInstrument }) {
  const api = useSessionApi();
  const owner = useMemo<EffectOwner>(() => ({ kind: 'track', id: track.id }), [track.id]);
  const stateHash = useMirror(
    (mirror) => selectCanonical(mirror)?.pluginStateHashes?.[instrument.id] ?? null,
  );
  const { source } = instrument;
  const presets = useSessionQuery(
    useMemo(
      () => ({
        key: `mobile-presets:${instrument.id}`,
        inputs: [],
        load: async () => {
          const { capabilities } = await api.inspectDevice(owner, instrument.id);
          return capabilities.presets ? api.listPluginPresets(owner, instrument.id) : [];
        },
      }),
      [api, instrument.id, owner],
    ),
  );
  const hasPresets = !!presets.data?.length;
  const current = useSessionQuery(
    useMemo(
      () => ({
        key: `mobile-preset:${instrument.id}`,
        inputs: [stateHash, source],
        load: () => api.getPluginPreset(owner, instrument.id),
      }),
      [api, instrument.id, owner, source, stateHash],
    ),
    { keepPrevious: true, enabled: hasPresets },
  );
  return (
    <SoundList
      trackId={track.id}
      loading={!presets.data}
      error={presets.error ?? current.error}
      emptyText="This plug-in has no presets"
      sounds={(presets.data ?? []).map(({ index, name }) => ({ id: String(index), name }))}
      currentId={current.data ? String(current.data.index) : null}
      apply={(id) => api.setPluginPreset(owner, instrument.id, Number(id))}
    />
  );
}

function BuiltInSounds({ track }: { track: Track }) {
  const api = useSessionApi();
  const catalog = useSessionQuery('catalogInstruments');
  const { currentId, items } = soundChoices(track, catalog.data?.items ?? []);
  return (
    <SoundList
      trackId={track.id}
      loading={!catalog.data}
      error={catalog.error}
      emptyText="No other sounds"
      sounds={items}
      currentId={currentId}
      apply={(id) => api.applyInstrument(track.id, id)}
    />
  );
}

interface SoundListProps {
  trackId: string;
  loading: boolean;
  error: string | null;
  emptyText: string;
  sounds: readonly { readonly id: string; readonly name: string }[];
  currentId: string | null;
  apply: (id: string) => Promise<ArrangementMutationResult>;
}

function SoundList({
  trackId,
  loading,
  error,
  emptyText,
  sounds,
  currentId,
  apply,
}: SoundListProps) {
  const commit = useSessionCommand(`sound:${trackId}`);
  const editable = useEditable();
  const [pending, setPending] = useState<string | null>(null);

  if (error) return <InlineMessage tone="danger">{error}</InlineMessage>;
  if (loading)
    return (
      <p className={styles.status}>
        <Spinner /> Loading…
      </p>
    );
  if (sounds.length === 0) return <p className={styles.status}>{emptyText}</p>;

  const choose = async (id: string) => {
    setPending(id);
    await commit(apply(id), {
      onError: (message) => notify.error('Sound could not be changed', { cause: message }),
    });
    setPending(null);
  };
  return (
    <>
      {sounds.map(({ id, name }) => (
        <SheetRow
          key={id}
          label={name}
          busy={id === pending}
          mark={id === currentId ? 'current' : undefined}
          aria-pressed={id === currentId}
          disabled={(!editable || pending !== null) && id !== pending}
          onClick={() => {
            if (pending === null && id !== currentId) void choose(id);
          }}
        />
      ))}
    </>
  );
}
