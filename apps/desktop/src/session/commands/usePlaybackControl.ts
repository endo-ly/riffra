import { useCallback, useSyncExternalStore } from 'react';
import { isAudioEngineUsable } from '@/model/audio-status';
import { useMirror, useSessionContext } from '../session-context';
import { decidePlayback, hostOutputKind } from './listening';

export interface PlaybackControl {
  readonly kind: 'play' | 'pause' | 'busy';
  readonly label: string;
  readonly title: string;
  readonly disabled: boolean;
  readonly onPress: () => void;
}

/** What the Play button shows, and the transport action pressing it runs. */
export function usePlaybackControl(): PlaybackControl {
  const { api, actions } = useSessionContext();
  const subscribe = useCallback(
    (listener: () => void) => api.output?.subscribe(listener) ?? (() => undefined),
    [api],
  );
  const outputKind = useSyncExternalStore(subscribe, () => hostOutputKind(api));
  const transportState = useMirror((mirror) => mirror.transportStatus?.state);
  const audioUsable = useMirror((mirror) => isAudioEngineUsable(mirror.audioStatus));
  const audioMessage = useMirror((mirror) => mirror.audioStatus.message);
  const decision = decidePlayback(transportState, outputKind, audioUsable);
  const { togglePlayback } = actions.transport;
  const onPress = useCallback(() => {
    void togglePlayback();
  }, [togglePlayback]);

  if (decision.busy) {
    return {
      kind: 'busy',
      label: 'Play',
      title:
        decision.action === 'stopOutput'
          ? 'Stop connecting to the host'
          : 'Stop preparing playback',
      disabled: false,
      onPress,
    };
  }
  if (decision.action === 'pause') {
    return {
      kind: 'pause',
      label: 'Pause playback',
      title: 'Pause playback',
      disabled: false,
      onPress,
    };
  }
  const label = transportState === 'paused' ? 'Resume playback' : 'Play';
  return {
    kind: 'play',
    label,
    title: decision.disabled ? audioMessage : label,
    disabled: decision.disabled,
    onPress,
  };
}
