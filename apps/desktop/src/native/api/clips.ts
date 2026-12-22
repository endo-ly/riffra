import type {
  ArrangementMutationResult,
  AssetId,
  AudioClipMove,
  AudioClipPatch,
  ClipId,
  FrameRange,
  MidiClipMove,
  MidiClipPatch,
  TrackId,
} from '@/model/generated';
import type { HostBridge } from '@/native/invoke';

export interface ClipApi {
  addAudioClipToArrangement(
    assetId: AssetId,
    name: string,
    startTick?: number,
    trackId?: TrackId,
  ): Promise<ArrangementMutationResult>;
  addMidiClipToArrangement(
    assetId: AssetId,
    name: string,
    startTick?: number,
    trackId?: TrackId,
  ): Promise<ArrangementMutationResult>;
  createMidiClip(
    trackId: TrackId,
    startTick: number,
    durationTicks: number,
    name?: string,
  ): Promise<ArrangementMutationResult>;
  updateAudioClip(clipId: ClipId, patch: AudioClipPatch): Promise<ArrangementMutationResult>;
  updateMidiClip(clipId: ClipId, patch: MidiClipPatch): Promise<ArrangementMutationResult>;
  removeTimelineClips(
    audioClipIds: ClipId[],
    midiClipIds: ClipId[],
  ): Promise<ArrangementMutationResult>;
  trimAudioClip(
    clipId: ClipId,
    startTick: number,
    sourceRange: FrameRange,
  ): Promise<ArrangementMutationResult>;
  splitAudioClip(clipId: ClipId, splitTick: number): Promise<ArrangementMutationResult>;
  duplicateAudioClip(clipId: ClipId): Promise<ArrangementMutationResult>;
  moveAudioClips(moves: AudioClipMove[]): Promise<ArrangementMutationResult>;
  moveMidiClips(moves: MidiClipMove[]): Promise<ArrangementMutationResult>;
  trimMidiClip(
    clipId: ClipId,
    startTick: number,
    durationTicks: number,
  ): Promise<ArrangementMutationResult>;
  mergeAudioClips(firstClipId: ClipId, secondClipId: ClipId): Promise<ArrangementMutationResult>;
  mergeMidiClips(firstClipId: ClipId, secondClipId: ClipId): Promise<ArrangementMutationResult>;
  splitMidiClip(clipId: ClipId, splitTick: number): Promise<ArrangementMutationResult>;
  duplicateMidiClip(clipId: ClipId): Promise<ArrangementMutationResult>;
  pasteTimelineClips(
    audioClipIds: ClipId[],
    midiClipIds: ClipId[],
    startTick: number,
  ): Promise<ArrangementMutationResult>;
  crossfadeAudioClips(firstId: ClipId, secondId: ClipId): Promise<ArrangementMutationResult>;
}

export function createClipApi(bridge: HostBridge): ClipApi {
  async function addAudioClipToArrangement(
    assetId: AssetId,
    name: string,
    startTick?: number,
    trackId?: TrackId,
  ): Promise<ArrangementMutationResult> {
    return bridge.dispatchControl({
      command: 'clip.audio.add-asset',
      params: { assetId, name, startTick: startTick ?? null, trackId: trackId ?? null },
    });
  }

  async function addMidiClipToArrangement(
    assetId: AssetId,
    name: string,
    startTick?: number,
    trackId?: TrackId,
  ): Promise<ArrangementMutationResult> {
    return bridge.dispatchControl({
      command: 'clip.midi.add-asset',
      params: { assetId, name, startTick: startTick ?? null, trackId: trackId ?? null },
    });
  }

  async function createMidiClip(
    trackId: TrackId,
    startTick: number,
    durationTicks: number,
    name?: string,
  ): Promise<ArrangementMutationResult> {
    return bridge.dispatchControl({
      command: 'clip.midi.create',
      params: { trackId, startTick, durationTicks, name: name ?? null },
    });
  }

  async function updateAudioClip(
    clipId: ClipId,
    patch: AudioClipPatch,
  ): Promise<ArrangementMutationResult> {
    return bridge.dispatchControl({ command: 'clip.audio.update', params: { clipId, patch } });
  }

  async function updateMidiClip(
    clipId: ClipId,
    patch: MidiClipPatch,
  ): Promise<ArrangementMutationResult> {
    return bridge.dispatchControl({ command: 'clip.midi.update', params: { clipId, patch } });
  }

  async function removeTimelineClips(
    audioClipIds: ClipId[],
    midiClipIds: ClipId[],
  ): Promise<ArrangementMutationResult> {
    return bridge.dispatchControl({
      command: 'clip.remove',
      params: { audioClipIds, midiClipIds },
    });
  }

  async function trimAudioClip(
    clipId: ClipId,
    startTick: number,
    sourceRange: FrameRange,
  ): Promise<ArrangementMutationResult> {
    return bridge.dispatchControl({
      command: 'clip.audio.trim',
      params: { clipId, startTick, sourceRange },
    });
  }

  async function splitAudioClip(
    clipId: ClipId,
    splitTick: number,
  ): Promise<ArrangementMutationResult> {
    return bridge.dispatchControl({ command: 'clip.audio.split', params: { clipId, splitTick } });
  }

  async function duplicateAudioClip(clipId: ClipId): Promise<ArrangementMutationResult> {
    return bridge.dispatchControl({ command: 'clip.audio.duplicate', params: { clipId } });
  }

  async function moveAudioClips(moves: AudioClipMove[]): Promise<ArrangementMutationResult> {
    return bridge.dispatchControl({ command: 'clip.audio.move', params: { moves } });
  }

  async function moveMidiClips(moves: MidiClipMove[]): Promise<ArrangementMutationResult> {
    return bridge.dispatchControl({ command: 'clip.midi.move', params: { moves } });
  }

  async function trimMidiClip(
    clipId: ClipId,
    startTick: number,
    durationTicks: number,
  ): Promise<ArrangementMutationResult> {
    return bridge.dispatchControl({
      command: 'clip.midi.trim',
      params: { clipId, startTick, durationTicks },
    });
  }

  async function mergeAudioClips(
    firstClipId: ClipId,
    secondClipId: ClipId,
  ): Promise<ArrangementMutationResult> {
    return bridge.dispatchControl({
      command: 'clip.audio.merge',
      params: { firstClipId, secondClipId },
    });
  }

  async function mergeMidiClips(
    firstClipId: ClipId,
    secondClipId: ClipId,
  ): Promise<ArrangementMutationResult> {
    return bridge.dispatchControl({
      command: 'clip.midi.merge',
      params: { firstClipId, secondClipId },
    });
  }

  async function splitMidiClip(
    clipId: ClipId,
    splitTick: number,
  ): Promise<ArrangementMutationResult> {
    return bridge.dispatchControl({ command: 'clip.midi.split', params: { clipId, splitTick } });
  }

  async function duplicateMidiClip(clipId: ClipId): Promise<ArrangementMutationResult> {
    return bridge.dispatchControl({ command: 'clip.midi.duplicate', params: { clipId } });
  }

  async function pasteTimelineClips(
    audioClipIds: ClipId[],
    midiClipIds: ClipId[],
    startTick: number,
  ): Promise<ArrangementMutationResult> {
    return bridge.dispatchControl({
      command: 'clip.paste',
      params: { audioClipIds, midiClipIds, startTick },
    });
  }

  async function crossfadeAudioClips(
    firstId: ClipId,
    secondId: ClipId,
  ): Promise<ArrangementMutationResult> {
    return bridge.dispatchControl({
      command: 'clip.audio.crossfade',
      params: { firstClipId: firstId, secondClipId: secondId },
    });
  }

  return {
    addAudioClipToArrangement,
    addMidiClipToArrangement,
    createMidiClip,
    updateAudioClip,
    updateMidiClip,
    removeTimelineClips,
    trimAudioClip,
    splitAudioClip,
    duplicateAudioClip,
    moveAudioClips,
    moveMidiClips,
    trimMidiClip,
    mergeAudioClips,
    mergeMidiClips,
    splitMidiClip,
    duplicateMidiClip,
    pasteTimelineClips,
    crossfadeAudioClips,
  };
}
