import type {
  ArrangementMutationResult,
  AudioStatus,
  AudioTakeVariant,
  ClipId,
  RecordingSessionId,
  TakeId,
} from '@/model/generated';
import type { HostBridge } from '@/native/invoke';

export interface TakeApi {
  setAudioClipTakeVariant(
    clipId: ClipId,
    variant: AudioTakeVariant,
  ): Promise<ArrangementMutationResult>;
  startTakeComparison(takeId: TakeId): Promise<AudioStatus>;
  switchTakeComparisonVariant(variant: AudioTakeVariant): Promise<AudioStatus>;
  stopTakeComparison(): Promise<AudioStatus>;
  activateTake(sessionId: RecordingSessionId, takeId: TakeId): Promise<ArrangementMutationResult>;
  placeTakeAsSeparateClip(takeId: TakeId): Promise<ArrangementMutationResult>;
}

export function createTakeApi(bridge: HostBridge): TakeApi {
  async function setAudioClipTakeVariant(
    clipId: ClipId,
    variant: AudioTakeVariant,
  ): Promise<ArrangementMutationResult> {
    return bridge.dispatchControl({
      command: 'clip.audio.take-variant.set',
      params: { clipId, variant },
    });
  }

  async function startTakeComparison(takeId: TakeId): Promise<AudioStatus> {
    return bridge.dispatchControl({ command: 'take.comparison.start', params: { takeId } });
  }

  async function switchTakeComparisonVariant(variant: AudioTakeVariant): Promise<AudioStatus> {
    return bridge.dispatchControl({ command: 'take.comparison.switch', params: { variant } });
  }

  async function stopTakeComparison(): Promise<AudioStatus> {
    return bridge.dispatchControl({ command: 'take.comparison.stop', params: {} });
  }

  async function activateTake(
    sessionId: RecordingSessionId,
    takeId: TakeId,
  ): Promise<ArrangementMutationResult> {
    return bridge.dispatchControl({ command: 'take.activate', params: { sessionId, takeId } });
  }

  async function placeTakeAsSeparateClip(takeId: TakeId): Promise<ArrangementMutationResult> {
    return bridge.dispatchControl({ command: 'take.place-separate-clip', params: { takeId } });
  }

  return {
    setAudioClipTakeVariant,
    startTakeComparison,
    switchTakeComparisonVariant,
    stopTakeComparison,
    activateTake,
    placeTakeAsSeparateClip,
  };
}
