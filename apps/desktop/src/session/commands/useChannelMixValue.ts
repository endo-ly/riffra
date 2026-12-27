import { useCallback, useMemo } from 'react';
import type { ClientCanonicalState, EffectOwner, MixBus, Track } from '@/model/generated';
import { asTrackId } from '@/model/ids';
import { useSessionContext } from '../session-context';
import { usePreviewedValue } from './usePreviewedValue';

type MixParameter = 'gainDb' | 'pan';

/** Shares the preview and commit lifecycle for a track or mix bus parameter. */
export function useChannelMixValue(
  channel: Track | MixBus,
  parameter: MixParameter,
  options: {
    sessionId: string;
    disabled?: boolean;
    /** Sends Runtime previews while dragging; off for clients that only commit. */
    preview?: boolean;
    onError?: (message: string) => void;
  },
) {
  const { api } = useSessionContext();
  const owner = useMemo(
    (): Exclude<EffectOwner, { kind: 'master' }> =>
      channel.kind === 'group' || channel.kind === 'return'
        ? { kind: 'bus', id: channel.id }
        : { kind: 'track', id: asTrackId(channel.id) },
    [channel.id, channel.kind],
  );
  const read = useCallback(
    (canonical: ClientCanonicalState) => {
      const { arrangement } = canonical.session;
      const channels = owner.kind === 'bus' ? arrangement.mixer.buses : arrangement.tracks;
      return channels.find((candidate) => candidate.id === owner.id)?.[parameter];
    },
    [owner, parameter],
  );
  const submit = useCallback(
    (value: number) => {
      const patch = { [parameter]: value } as { gainDb?: number; pan?: number };
      return owner.kind === 'bus'
        ? api.updateMixBus(owner.id, patch)
        : api.updateTrack(owner.id, patch);
    },
    [api, owner, parameter],
  );
  const preview = useCallback(
    (value: number) => api.previewChannelMix(owner, { [parameter]: value }),
    [api, owner, parameter],
  );
  const previewValue = options.preview === false ? undefined : preview;

  return usePreviewedValue({
    value: channel[parameter],
    sessionId: options.sessionId,
    target: `${owner.kind}:${owner.id}:${parameter}`,
    read,
    submit,
    preview: previewValue,
    disabled: options.disabled,
    onError: options.onError,
  });
}
