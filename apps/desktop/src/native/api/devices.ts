import type {
  ArrangementMutationResult,
  DeviceId,
  DeviceInspection,
  DeviceParameterInfo,
  EffectOwner,
  InstrumentMidiInspection,
  InstrumentMidiSettings,
  InstrumentTrackSource,
  InternalEffectType,
  InternalParamValue,
  NativeEffectAddSpec,
  PluginEntry,
  PluginPresetInfo,
  TrackId,
} from '@/model/generated';
import type { HostBridge } from '@/native/invoke';

/** What to insert when a Track, Bus, Master, or Rig gains an effect. */
export type EffectAddSource = { pluginPath: string } | { native: NativeEffectAddSpec };

export interface DeviceApi {
  createInstrumentTrack(
    name: string,
    source: InstrumentTrackSource,
  ): Promise<ArrangementMutationResult>;
  applyInstrument(trackId: TrackId, instrumentId: string): Promise<ArrangementMutationResult>;
  getInstrumentMidiSettings(trackId: TrackId): Promise<InstrumentMidiInspection>;
  setInstrumentMidiSettings(
    trackId: TrackId,
    settings: InstrumentMidiSettings,
  ): Promise<ArrangementMutationResult>;
  setTrackVst3Instrument(trackId: TrackId, pluginPath: string): Promise<ArrangementMutationResult>;
  clearTrackInstrument(trackId: TrackId): Promise<ArrangementMutationResult>;
  addEffect(owner: EffectOwner, source: EffectAddSource): Promise<ArrangementMutationResult>;
  removeEffect(owner: EffectOwner, deviceId: DeviceId): Promise<ArrangementMutationResult>;
  reorderEffects(
    owner: EffectOwner,
    orderedDeviceIds: DeviceId[],
  ): Promise<ArrangementMutationResult>;
  setDeviceBypassed(
    owner: EffectOwner,
    deviceId: DeviceId,
    bypassed: boolean,
  ): Promise<ArrangementMutationResult>;
  setDeviceParameter(
    owner: EffectOwner,
    deviceId: DeviceId,
    parameterIndex: number,
    value: number,
  ): Promise<ArrangementMutationResult>;
  /** Auditions a VST3 parameter value without changing canonical state. */
  previewDeviceParameter(
    owner: EffectOwner,
    deviceId: DeviceId,
    parameterIndex: number,
    value: number,
  ): Promise<void>;
  /** Applies native effect parameters as one canonical commit. */
  setNativeEffectParams(
    owner: EffectOwner,
    deviceId: DeviceId,
    params: Record<string, InternalParamValue>,
    effectType?: InternalEffectType,
  ): Promise<ArrangementMutationResult>;
  /** Auditions native effect parameters without changing canonical state. */
  previewNativeEffectParams(
    owner: EffectOwner,
    deviceId: DeviceId,
    parameterValues: number[],
  ): Promise<void>;
  openPluginEditor(owner: EffectOwner, deviceId: DeviceId): Promise<void>;
  inspectDevice(owner: EffectOwner, deviceId: DeviceId): Promise<DeviceInspection>;
  listDeviceParameters(owner: EffectOwner, deviceId: DeviceId): Promise<DeviceParameterInfo[]>;
  getDeviceParameter(
    owner: EffectOwner,
    deviceId: DeviceId,
    parameterIndex: number,
  ): Promise<DeviceParameterInfo>;
  formatDeviceParameterValue(
    owner: EffectOwner,
    deviceId: DeviceId,
    parameterIndex: number,
    value: number,
  ): Promise<string>;
  listPluginPresets(owner: EffectOwner, deviceId: DeviceId): Promise<PluginPresetInfo[]>;
  getPluginPreset(owner: EffectOwner, deviceId: DeviceId): Promise<PluginPresetInfo>;
  setPluginPreset(
    owner: EffectOwner,
    deviceId: DeviceId,
    presetIndex: number,
  ): Promise<ArrangementMutationResult>;
  listPlugins(): Promise<PluginEntry[]>;
  setPluginRealtimeWarmUp(pluginId: string, warmUpSeconds: number | null): Promise<PluginEntry>;
  setPluginOwnScore(pluginId: string, playsOwnScore: boolean): Promise<PluginEntry>;
}

export function createDeviceApi(bridge: HostBridge): DeviceApi {
  async function createInstrumentTrack(
    name: string,
    source: InstrumentTrackSource,
  ): Promise<ArrangementMutationResult> {
    return bridge.dispatchControl({ command: 'instrument.track.create', params: { name, source } });
  }

  async function applyInstrument(
    trackId: TrackId,
    instrumentId: string,
  ): Promise<ArrangementMutationResult> {
    return bridge.dispatchControl({
      command: 'instrument.apply',
      params: { trackId, instrumentId },
    });
  }

  async function getInstrumentMidiSettings(trackId: TrackId) {
    return bridge.dispatchControl({ command: 'instrument.midi.get', params: { trackId } });
  }

  async function setInstrumentMidiSettings(
    trackId: TrackId,
    settings: InstrumentMidiSettings,
  ): Promise<ArrangementMutationResult> {
    return bridge.dispatchControl({
      command: 'instrument.midi.set',
      params: { trackId, settings },
    });
  }

  async function setTrackVst3Instrument(
    trackId: TrackId,
    pluginPath: string,
  ): Promise<ArrangementMutationResult> {
    return bridge.dispatchControl({
      command: 'instrument.vst3.set',
      params: { trackId, pluginPath },
    });
  }

  async function clearTrackInstrument(trackId: TrackId): Promise<ArrangementMutationResult> {
    return bridge.dispatchControl({ command: 'instrument.clear', params: { trackId } });
  }

  async function addEffect(
    owner: EffectOwner,
    source: EffectAddSource,
  ): Promise<ArrangementMutationResult> {
    return bridge.dispatchControl({ command: 'effect.add', params: { owner, ...source } });
  }

  async function removeEffect(
    owner: EffectOwner,
    deviceId: DeviceId,
  ): Promise<ArrangementMutationResult> {
    return bridge.dispatchControl({ command: 'effect.remove', params: { owner, deviceId } });
  }

  async function reorderEffects(
    owner: EffectOwner,
    orderedDeviceIds: DeviceId[],
  ): Promise<ArrangementMutationResult> {
    return bridge.dispatchControl({
      command: 'effect.reorder',
      params: { owner, deviceIds: orderedDeviceIds },
    });
  }

  async function setDeviceBypassed(
    owner: EffectOwner,
    deviceId: DeviceId,
    bypassed: boolean,
  ): Promise<ArrangementMutationResult> {
    return bridge.dispatchControl({
      command: 'device.bypass',
      params: { owner, deviceId, bypassed },
    });
  }

  async function setDeviceParameter(
    owner: EffectOwner,
    deviceId: DeviceId,
    parameterIndex: number,
    value: number,
  ): Promise<ArrangementMutationResult> {
    const result = await bridge.dispatchControl({
      command: 'device.parameter.set',
      params: { owner, deviceId, parameterIndex, value },
    });
    return result.mutation;
  }

  async function previewDeviceParameter(
    owner: EffectOwner,
    deviceId: DeviceId,
    parameterIndex: number,
    value: number,
  ): Promise<void> {
    await bridge.dispatchControl({
      command: 'device.parameter.preview',
      params: { owner, deviceId, parameterIndex, value },
    });
  }

  async function setNativeEffectParams(
    owner: EffectOwner,
    deviceId: DeviceId,
    params: Record<string, InternalParamValue>,
    effectType?: InternalEffectType,
  ): Promise<ArrangementMutationResult> {
    return bridge.dispatchControl({
      command: 'effect.native.set',
      params: { owner, deviceId, ...(effectType ? { effectType } : {}), params },
    });
  }

  async function previewNativeEffectParams(
    owner: EffectOwner,
    deviceId: DeviceId,
    parameterValues: number[],
  ): Promise<void> {
    await bridge.dispatchControl({
      command: 'effect.native.preview',
      params: { owner, deviceId, parameterValues },
    });
  }

  async function openPluginEditor(owner: EffectOwner, deviceId: DeviceId): Promise<void> {
    await bridge.dispatchControl({ command: 'plugin.editor.open', params: { owner, deviceId } });
  }

  function inspectDevice(owner: EffectOwner, deviceId: DeviceId) {
    return bridge.dispatchControl({ command: 'device.inspect', params: { owner, deviceId } });
  }

  function listDeviceParameters(owner: EffectOwner, deviceId: DeviceId) {
    return bridge.dispatchControl({
      command: 'device.parameter.list',
      params: { owner, deviceId },
    });
  }

  function getDeviceParameter(owner: EffectOwner, deviceId: DeviceId, parameterIndex: number) {
    return bridge.dispatchControl({
      command: 'device.parameter.get',
      params: { owner, deviceId, parameterIndex },
    });
  }

  async function formatDeviceParameterValue(
    owner: EffectOwner,
    deviceId: DeviceId,
    parameterIndex: number,
    value: number,
  ): Promise<string> {
    return bridge.dispatchControl({
      command: 'device.parameter.format',
      params: { owner, deviceId, parameterIndex, value },
    });
  }

  function listPluginPresets(owner: EffectOwner, deviceId: DeviceId) {
    return bridge.dispatchControl({ command: 'plugin.preset.list', params: { owner, deviceId } });
  }

  function getPluginPreset(owner: EffectOwner, deviceId: DeviceId) {
    return bridge.dispatchControl({ command: 'plugin.preset.get', params: { owner, deviceId } });
  }

  function setPluginPreset(owner: EffectOwner, deviceId: DeviceId, presetIndex: number) {
    return bridge.dispatchControl({
      command: 'plugin.preset.set',
      params: { owner, deviceId, presetIndex },
    });
  }

  function listPlugins() {
    return bridge.dispatchControl({ command: 'plugin.catalog.list', params: {} });
  }

  function setPluginRealtimeWarmUp(pluginId: string, warmUpSeconds: number | null) {
    return bridge.dispatchControl({
      command: 'plugin.catalog.realtime',
      params: { pluginId, warmUpSeconds },
    });
  }

  function setPluginOwnScore(pluginId: string, playsOwnScore: boolean) {
    return bridge.dispatchControl({
      command: 'plugin.catalog.own-score',
      params: { pluginId, playsOwnScore },
    });
  }

  return {
    createInstrumentTrack,
    applyInstrument,
    getInstrumentMidiSettings,
    setInstrumentMidiSettings,
    setTrackVst3Instrument,
    clearTrackInstrument,
    addEffect,
    removeEffect,
    reorderEffects,
    setDeviceBypassed,
    setDeviceParameter,
    previewDeviceParameter,
    setNativeEffectParams,
    previewNativeEffectParams,
    openPluginEditor,
    inspectDevice,
    listDeviceParameters,
    getDeviceParameter,
    formatDeviceParameterValue,
    listPluginPresets,
    getPluginPreset,
    setPluginPreset,
    listPlugins,
    setPluginRealtimeWarmUp,
    setPluginOwnScore,
  };
}
