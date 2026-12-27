import type { TransportState } from '@/model/generated';
import { logNativeError } from '@/native/invoke';
import { HostOutputStoppedError, type HostOutputState } from '@/native/output/host-output';
import type { NativeApi } from '@/native/native-api';
import type { SessionStore } from '../store';

export type PlaybackAction = 'play' | 'pause' | 'connect' | 'stopTransport' | 'stopOutput';

export interface PlaybackDecision {
  readonly action: PlaybackAction;
  readonly busy: boolean;
  readonly disabled: boolean;
}

/** The single table that maps transport and output state to the playback control. */
export function decidePlayback(
  transportState: TransportState | undefined,
  outputKind: HostOutputState['kind'],
  audioUsable: boolean,
): PlaybackDecision {
  if (outputKind === 'connecting') return { action: 'stopOutput', busy: true, disabled: false };
  if (transportState === 'starting')
    return { action: 'stopTransport', busy: true, disabled: false };
  if (transportState === 'playing') {
    if (outputKind === 'listening') return { action: 'pause', busy: false, disabled: false };
    return { action: 'connect', busy: false, disabled: !audioUsable };
  }
  return { action: 'play', busy: false, disabled: !audioUsable };
}

export function hostOutputKind(api: Pick<NativeApi, 'output'>): HostOutputState['kind'] {
  return api.output?.state.kind ?? 'listening';
}

/** Runs playback and preview operations after this device can hear the Host. */
export function createListening(api: Pick<NativeApi, 'output'>, store: SessionStore) {
  const withListening = <T>(operation: () => Promise<T>): Promise<T | undefined> => {
    const output = api.output;
    if (!output) return operation();
    const silence = !store.getState().view.workspace.computerSpeakers;
    if (output.state.kind === 'listening') {
      void output.start(silence).catch(logNativeError('startHostOutput'));
      return operation();
    }
    return output.start(silence).then(
      () => operation(),
      (error: unknown) => {
        if (error instanceof HostOutputStoppedError) return undefined;
        throw error;
      },
    );
  };

  return {
    withListening,
    connect: () => withListening(async () => undefined).then(() => undefined),
    stop: () => {
      api.output?.stop();
    },
  };
}

export type ListeningActions = ReturnType<typeof createListening>;
