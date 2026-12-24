interface AssetPreviewOptions {
  startMs?: number;
  endMs?: number | null;
  looped?: boolean;
  gain?: number;
}

import type {
  AssetId,
  AudioDeviceProbe,
  AudioDriverConfig,
  AudioStatus,
  DeviceChannels,
  TrackId,
} from '@/model/generated';

import type { HostBridge } from '@/native/invoke';

export interface AudioApi {
  probeAudioDevices(refresh: boolean): Promise<AudioDeviceProbe>;
  probeDeviceChannels(
    driver: string,
    inputDevice: string,
    outputDevice: string,
  ): Promise<DeviceChannels>;
  previewAsset(assetId: AssetId, options: AssetPreviewOptions): Promise<AudioStatus>;
  previewInstrument(instrumentId: string): Promise<AudioStatus>;
  stopInstrumentPreview(): Promise<AudioStatus>;
  openPluginAudition(pluginPath: string): Promise<AudioStatus>;
  stopPreview(): Promise<AudioStatus>;
  getAudioStatus(): Promise<AudioStatus>;
  setEmergencyMute(muted: boolean): Promise<AudioStatus>;
  resetFeedbackProtection(): Promise<AudioStatus>;
  resetOutputOverload(): Promise<AudioStatus>;
  recoverAudioDevice(): Promise<AudioStatus>;
  retryStartupRuntime(): Promise<AudioStatus>;
  setAudioDriver(config: AudioDriverConfig): Promise<AudioStatus>;
  enableMidiListening(): Promise<AudioStatus>;
  disableMidiListening(): Promise<AudioStatus>;
  sendMidiToTrack(trackId: TrackId, bytes: number[]): Promise<void>;
  setLiveMidiTarget(trackId: TrackId | null): Promise<void>;
  panicMidiTrack(trackId: TrackId): Promise<void>;
}

export function createAudioApi(bridge: HostBridge): AudioApi {
  async function probeAudioDevices(refresh: boolean): Promise<AudioDeviceProbe> {
    return bridge.dispatchControl({ command: 'audio.probe', params: { refresh } });
  }

  async function probeDeviceChannels(
    driver: string,
    inputDevice: string,
    outputDevice: string,
  ): Promise<DeviceChannels> {
    return bridge.dispatchControl({
      command: 'audio.probe-channels',
      params: { driver, inputDevice, outputDevice },
    });
  }

  function previewAsset(assetId: AssetId, options: AssetPreviewOptions): Promise<AudioStatus> {
    return bridge.dispatchControl({
      command: 'asset.preview',
      params: {
        assetId,
        startMs: options.startMs ?? 0,
        endMs: options.endMs ?? null,
        looped: options.looped ?? false,
        gain: options.gain ?? 1,
      },
    });
  }

  function previewInstrument(instrumentId: string): Promise<AudioStatus> {
    return bridge.dispatchControl({ command: 'instrument.preview', params: { instrumentId } });
  }

  function stopInstrumentPreview(): Promise<AudioStatus> {
    return bridge.dispatchControl({ command: 'instrument.preview.stop', params: {} });
  }

  function openPluginAudition(pluginPath: string): Promise<AudioStatus> {
    return bridge.dispatchControl({ command: 'plugin.audition.open', params: { pluginPath } });
  }

  function stopPreview(): Promise<AudioStatus> {
    return bridge.dispatchControl({ command: 'asset.stop-preview', params: {} });
  }

  async function getAudioStatus(): Promise<AudioStatus> {
    return bridge.dispatchControl({ command: 'audio.status', params: {} });
  }

  async function setEmergencyMute(muted: boolean): Promise<AudioStatus> {
    return bridge.dispatchControl({ command: 'audio.emergency-mute', params: { muted } });
  }

  async function resetFeedbackProtection(): Promise<AudioStatus> {
    return bridge.dispatchControl({ command: 'audio.feedback-protection.reset', params: {} });
  }

  async function resetOutputOverload(): Promise<AudioStatus> {
    return bridge.dispatchControl({ command: 'audio.output-overload.reset', params: {} });
  }

  function recoverAudioDevice(): Promise<AudioStatus> {
    return bridge.dispatchControl({ command: 'audio.recover', params: {} });
  }

  async function retryStartupRuntime(): Promise<AudioStatus> {
    return bridge.dispatchControl({ command: 'audio.startup-retry', params: {} });
  }

  async function setAudioDriver(config: AudioDriverConfig): Promise<AudioStatus> {
    return bridge.dispatchControl({ command: 'audio.driver.set', params: config });
  }

  function enableMidiListening(): Promise<AudioStatus> {
    return bridge.dispatchControl({ command: 'midi.listening.enable', params: {} });
  }

  function disableMidiListening(): Promise<AudioStatus> {
    return bridge.dispatchControl({ command: 'midi.listening.disable', params: {} });
  }

  async function sendMidiToTrack(trackId: TrackId, bytes: number[]): Promise<void> {
    await bridge.dispatchControl({ command: 'midi.send', params: { trackId, bytes } });
  }

  async function setLiveMidiTarget(trackId: TrackId | null): Promise<void> {
    await bridge.dispatchControl({ command: 'midi.target.set', params: { trackId } });
  }

  async function panicMidiTrack(trackId: TrackId): Promise<void> {
    await bridge.dispatchControl({ command: 'midi.panic', params: { trackId } });
  }

  return {
    probeAudioDevices,
    probeDeviceChannels,
    previewAsset,
    previewInstrument,
    stopInstrumentPreview,
    openPluginAudition,
    stopPreview,
    getAudioStatus,
    setEmergencyMute,
    resetFeedbackProtection,
    resetOutputOverload,
    recoverAudioDevice,
    retryStartupRuntime,
    setAudioDriver,
    enableMidiListening,
    disableMidiListening,
    sendMidiToTrack,
    setLiveMidiTarget,
    panicMidiTrack,
  };
}
