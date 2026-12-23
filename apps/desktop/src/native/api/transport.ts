import type { RuntimeProjectionStatus } from '@/model/generated';
import type { HostBridge } from '@/native/invoke';

export interface TransportApi {
  getRuntimeProjectionStatus(): Promise<RuntimeProjectionStatus>;
  retryRuntimeProjection(): Promise<RuntimeProjectionStatus>;
  playTimeline(): Promise<void>;
  pauseTimeline(): Promise<void>;
  stopTimeline(): Promise<void>;
  goToStartTimeline(): Promise<void>;
  seekTimeline(tick: number): Promise<void>;
}

export function createTransportApi(bridge: HostBridge): TransportApi {
  async function getRuntimeProjectionStatus(): Promise<RuntimeProjectionStatus> {
    return bridge.dispatchControl({ command: 'audio.projection.get', params: {} });
  }

  async function retryRuntimeProjection(): Promise<RuntimeProjectionStatus> {
    return bridge.dispatchControl({ command: 'audio.projection.retry', params: {} });
  }

  async function playTimeline(): Promise<void> {
    await bridge.dispatchControl({ command: 'transport.play', params: {} });
  }

  async function pauseTimeline(): Promise<void> {
    await bridge.dispatchControl({ command: 'transport.pause', params: {} });
  }

  async function stopTimeline(): Promise<void> {
    await bridge.dispatchControl({ command: 'transport.stop', params: {} });
  }

  async function goToStartTimeline(): Promise<void> {
    await bridge.dispatchControl({ command: 'transport.go-to-start', params: {} });
  }

  async function seekTimeline(tick: number): Promise<void> {
    await bridge.dispatchControl({ command: 'transport.seek', params: { tick } });
  }

  return {
    getRuntimeProjectionStatus,
    retryRuntimeProjection,
    playTimeline,
    pauseTimeline,
    stopTimeline,
    goToStartTimeline,
    seekTimeline,
  };
}
