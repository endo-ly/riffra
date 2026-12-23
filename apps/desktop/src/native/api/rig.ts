import type {
  DeviceId,
  DeviceParameterInfo,
  InternalEffectType,
  InternalParamValue,
  RigState,
} from '@/model/generated';
import type { EffectAddSource } from '@/native/api/devices';
import type { HostBridge } from '@/native/invoke';

export interface RigApi {
  getRigState(): Promise<RigState>;
  createRig(name: string, channelIndex: number): Promise<RigState>;
  updateRig(
    rigId: string,
    patch: { name?: string; channelIndex?: number; gainDb?: number },
  ): Promise<RigState>;
  duplicateRig(rigId: string): Promise<RigState>;
  deleteRig(rigId: string): Promise<RigState>;
  addRigEffect(rigId: string, source: EffectAddSource): Promise<RigState>;
  removeRigEffect(rigId: string, deviceId: DeviceId): Promise<RigState>;
  moveRigEffect(rigId: string, orderedDeviceIds: DeviceId[]): Promise<RigState>;
  setRigEffectBypassed(rigId: string, deviceId: DeviceId, bypassed: boolean): Promise<RigState>;
  listRigEffectParameters(rigId: string, deviceId: DeviceId): Promise<DeviceParameterInfo[]>;
  setRigNativeEffectParams(
    rigId: string,
    deviceId: DeviceId,
    params: Record<string, InternalParamValue>,
    effectType?: InternalEffectType,
  ): Promise<RigState>;
  startRig(rigId: string): Promise<RigState>;
  stopRig(): Promise<RigState>;
  openRigEditor(rigId: string, deviceId: DeviceId): Promise<void>;
}

export function createRigApi(bridge: HostBridge): RigApi {
  function getRigState() {
    return bridge.dispatchControl({ command: 'rig.list', params: {} });
  }

  function createRig(name: string, channelIndex: number) {
    return bridge.dispatchControl({ command: 'rig.create', params: { name, channelIndex } });
  }

  function updateRig(
    rigId: string,
    patch: { name?: string; channelIndex?: number; gainDb?: number },
  ) {
    return bridge.dispatchControl({ command: 'rig.update', params: { rigId, ...patch } });
  }

  function duplicateRig(rigId: string) {
    return bridge.dispatchControl({ command: 'rig.duplicate', params: { rigId } });
  }

  function deleteRig(rigId: string) {
    return bridge.dispatchControl({ command: 'rig.delete', params: { rigId } });
  }

  function addRigEffect(rigId: string, source: EffectAddSource) {
    return bridge.dispatchControl({ command: 'rig.effect.add', params: { rigId, ...source } });
  }

  function removeRigEffect(rigId: string, deviceId: DeviceId) {
    return bridge.dispatchControl({ command: 'rig.effect.remove', params: { rigId, deviceId } });
  }

  function moveRigEffect(rigId: string, orderedDeviceIds: DeviceId[]) {
    return bridge.dispatchControl({
      command: 'rig.effect.move',
      params: { rigId, deviceIds: orderedDeviceIds },
    });
  }

  function setRigEffectBypassed(rigId: string, deviceId: DeviceId, bypassed: boolean) {
    return bridge.dispatchControl({
      command: 'rig.effect.update',
      params: { rigId, deviceId, bypassed },
    });
  }

  function listRigEffectParameters(rigId: string, deviceId: DeviceId) {
    return bridge.dispatchControl({
      command: 'rig.effect.parameter.list',
      params: { rigId, deviceId },
    });
  }

  function setRigNativeEffectParams(
    rigId: string,
    deviceId: DeviceId,
    params: Record<string, InternalParamValue>,
    effectType?: InternalEffectType,
  ) {
    return bridge.dispatchControl({
      command: 'rig.effect.native.set',
      params: {
        rigId,
        deviceId,
        ...(effectType ? { effectType } : {}),
        params,
      },
    });
  }

  function startRig(rigId: string) {
    return bridge.dispatchControl({ command: 'rig.start', params: { rigId } });
  }

  function stopRig() {
    return bridge.dispatchControl({ command: 'rig.stop', params: {} });
  }

  async function openRigEditor(rigId: string, deviceId: DeviceId): Promise<void> {
    await bridge.dispatchControl({ command: 'rig.editor.open', params: { rigId, deviceId } });
  }

  return {
    getRigState,
    createRig,
    updateRig,
    duplicateRig,
    deleteRig,
    addRigEffect,
    removeRigEffect,
    moveRigEffect,
    setRigEffectBypassed,
    listRigEffectParameters,
    setRigNativeEffectParams,
    startRig,
    stopRig,
    openRigEditor,
  };
}
