import type {
  ArrangementMutationResult,
  MidiInputRoute,
  TrackId,
  TrackKind,
} from '@/model/generated';
import type { TrackUpdateParams } from '@/model/generated';
import type { HostBridge } from '@/native/invoke';

export interface TrackApi {
  addTrack(name: string, kind: TrackKind): Promise<ArrangementMutationResult>;
  updateTrack(
    trackId: TrackId,
    patch: Omit<TrackUpdateParams, 'trackId'>,
  ): Promise<ArrangementMutationResult>;
  setTrackAudioInput(
    trackId: TrackId,
    channelIndex: number | null,
  ): Promise<ArrangementMutationResult>;
  setTrackMidiInput(trackId: TrackId, route: MidiInputRoute): Promise<ArrangementMutationResult>;
  removeTrack(trackId: TrackId): Promise<ArrangementMutationResult>;
  duplicateTrack(trackId: TrackId): Promise<ArrangementMutationResult>;
  reorderTrack(trackId: TrackId, targetIndex: number): Promise<ArrangementMutationResult>;
}

export function createTrackApi(bridge: HostBridge): TrackApi {
  async function addTrack(name: string, kind: TrackKind): Promise<ArrangementMutationResult> {
    return bridge.dispatchControl({ command: 'track.add', params: { name, kind } });
  }

  async function updateTrack(
    trackId: TrackId,
    patch: Omit<TrackUpdateParams, 'trackId'>,
  ): Promise<ArrangementMutationResult> {
    const command = { command: 'track.update', params: { trackId, ...patch } } as const;
    const fields = Object.keys(patch);
    const latestField =
      fields.length === 1 && ['muted', 'solo', 'armed', 'monitoring'].includes(fields[0] ?? '')
        ? fields[0]
        : null;
    if (latestField) {
      return bridge.dispatchLatestControl(command, `update_track:${trackId}:${latestField}`);
    }
    return bridge.dispatchControl(command);
  }

  async function setTrackAudioInput(
    trackId: TrackId,
    channelIndex: number | null,
  ): Promise<ArrangementMutationResult> {
    if (channelIndex === null) {
      return bridge.dispatchControl({ command: 'track.audio-input.clear', params: { trackId } });
    }
    return bridge.dispatchControl({
      command: 'track.audio-input.set',
      params: { trackId, channelIndex },
    });
  }

  async function setTrackMidiInput(
    trackId: TrackId,
    route: MidiInputRoute,
  ): Promise<ArrangementMutationResult> {
    if (route.deviceId === undefined && route.channel === undefined) {
      return bridge.dispatchControl({ command: 'track.midi-input.clear', params: { trackId } });
    }
    return bridge.dispatchControl({
      command: 'track.midi-input.set',
      params: { trackId, deviceId: route.deviceId, channel: route.channel },
    });
  }

  async function removeTrack(trackId: TrackId): Promise<ArrangementMutationResult> {
    return bridge.dispatchControl({ command: 'track.remove', params: { trackId } });
  }

  async function duplicateTrack(trackId: TrackId): Promise<ArrangementMutationResult> {
    return bridge.dispatchControl({ command: 'track.duplicate', params: { trackId } });
  }

  async function reorderTrack(
    trackId: TrackId,
    targetIndex: number,
  ): Promise<ArrangementMutationResult> {
    return bridge.dispatchControl({ command: 'track.reorder', params: { trackId, targetIndex } });
  }

  return {
    addTrack,
    updateTrack,
    setTrackAudioInput,
    setTrackMidiInput,
    removeTrack,
    duplicateTrack,
    reorderTrack,
  };
}
