import type {
  ArrangementMutationResult,
  DeviceId,
  EffectOwner,
  MixBusKind,
  MixBusPatch,
  SendId,
  SendPatch,
  SendPosition,
  SidechainSendId,
  SidechainSendPatch,
  TrackId,
} from '@/model/generated';
import type { HostBridge } from '@/native/invoke';

export interface MixerApi {
  addMixBus(name: string, kind: MixBusKind): Promise<ArrangementMutationResult>;
  updateMixBus(busId: string, patch: MixBusPatch): Promise<ArrangementMutationResult>;
  removeMixBus(busId: string): Promise<ArrangementMutationResult>;
  setTrackOutput(trackId: TrackId, busId: string | null): Promise<ArrangementMutationResult>;
  addSend(
    trackId: TrackId,
    returnBusId: string,
    levelDb: number,
    position: SendPosition,
  ): Promise<ArrangementMutationResult>;
  updateSend(sendId: SendId, patch: SendPatch): Promise<ArrangementMutationResult>;
  removeSend(sendId: SendId): Promise<ArrangementMutationResult>;
  addSidechainSend(
    sourceTrackId: TrackId,
    targetDeviceId: DeviceId,
    levelDb: number,
    position: SendPosition,
  ): Promise<ArrangementMutationResult>;
  updateSidechainSend(
    sidechainSendId: SidechainSendId,
    patch: SidechainSendPatch,
  ): Promise<ArrangementMutationResult>;
  removeSidechainSend(sidechainSendId: SidechainSendId): Promise<ArrangementMutationResult>;
  setMasterGainDb(gainDb: number): Promise<ArrangementMutationResult>;
  previewMasterGainDb(gainDb: number): Promise<void>;
  previewChannelMix(owner: EffectOwner, patch: { gainDb?: number; pan?: number }): Promise<void>;
  previewSendLevel(sendId: SendId, levelDb: number): Promise<void>;
  previewSidechainSendLevel(sidechainSendId: SidechainSendId, levelDb: number): Promise<void>;
}

export function createMixerApi(bridge: HostBridge): MixerApi {
  function addMixBus(name: string, kind: MixBusKind) {
    return bridge.dispatchControl({ command: 'mixer.bus.add', params: { name, kind } });
  }

  function updateMixBus(busId: string, patch: MixBusPatch) {
    return bridge.dispatchControl({ command: 'mixer.bus.update', params: { busId, patch } });
  }

  function removeMixBus(busId: string) {
    return bridge.dispatchControl({ command: 'mixer.bus.remove', params: { busId } });
  }

  function setTrackOutput(trackId: TrackId, busId: string | null) {
    return bridge.dispatchControl({ command: 'mixer.output.set', params: { trackId, busId } });
  }

  function addSend(trackId: TrackId, returnBusId: string, levelDb: number, position: SendPosition) {
    return bridge.dispatchControl({
      command: 'mixer.send.add',
      params: { trackId, returnBusId, levelDb, position },
    });
  }

  function updateSend(sendId: SendId, patch: SendPatch) {
    return bridge.dispatchControl({ command: 'mixer.send.update', params: { sendId, patch } });
  }

  function removeSend(sendId: SendId) {
    return bridge.dispatchControl({ command: 'mixer.send.remove', params: { sendId } });
  }

  function addSidechainSend(
    sourceTrackId: TrackId,
    targetDeviceId: DeviceId,
    levelDb: number,
    position: SendPosition,
  ) {
    return bridge.dispatchControl({
      command: 'mixer.sidechain.add',
      params: { sourceTrackId, targetDeviceId, levelDb, position },
    });
  }

  function updateSidechainSend(sidechainSendId: SidechainSendId, patch: SidechainSendPatch) {
    return bridge.dispatchControl({
      command: 'mixer.sidechain.update',
      params: { sidechainSendId, patch },
    });
  }

  function removeSidechainSend(sidechainSendId: SidechainSendId) {
    return bridge.dispatchControl({
      command: 'mixer.sidechain.remove',
      params: { sidechainSendId },
    });
  }

  async function setMasterGainDb(gainDb: number): Promise<ArrangementMutationResult> {
    return bridge.dispatchControl({ command: 'audio.master-gain.set', params: { gainDb } });
  }

  async function previewMasterGainDb(gainDb: number): Promise<void> {
    await bridge.dispatchControl({ command: 'audio.master-gain.preview', params: { gainDb } });
  }

  async function previewChannelMix(
    owner: EffectOwner,
    patch: { gainDb?: number; pan?: number },
  ): Promise<void> {
    await bridge.dispatchControl({
      command: 'mixer.channel.preview',
      params: { owner, gainDb: patch.gainDb, pan: patch.pan },
    });
  }

  async function previewSendLevel(sendId: SendId, levelDb: number): Promise<void> {
    await bridge.dispatchControl({ command: 'mixer.send.preview', params: { sendId, levelDb } });
  }

  async function previewSidechainSendLevel(
    sidechainSendId: SidechainSendId,
    levelDb: number,
  ): Promise<void> {
    await bridge.dispatchControl({
      command: 'mixer.sidechain.preview',
      params: { sidechainSendId, levelDb },
    });
  }

  return {
    addMixBus,
    updateMixBus,
    removeMixBus,
    setTrackOutput,
    addSend,
    updateSend,
    removeSend,
    addSidechainSend,
    updateSidechainSend,
    removeSidechainSend,
    setMasterGainDb,
    previewMasterGainDb,
    previewChannelMix,
    previewSendLevel,
    previewSidechainSendLevel,
  };
}
