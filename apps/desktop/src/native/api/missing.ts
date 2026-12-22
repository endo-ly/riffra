import type {
  ArrangementMutationResult,
  AssetId,
  DeviceId,
  MissingDependency,
} from '@/model/generated';
import type { HostBridge } from '@/native/invoke';

export interface MissingDependencyApi {
  getMissingDependencies(): Promise<MissingDependency[]>;
  relinkMissingDependency(assetId: AssetId, newPath: string): Promise<ArrangementMutationResult>;
  disableMissingPlugin(deviceId: DeviceId): Promise<ArrangementMutationResult>;
  replaceMissingTrackPlugin(
    deviceId: DeviceId,
    newPath: string,
  ): Promise<ArrangementMutationResult>;
}

export function createMissingDependencyApi(bridge: HostBridge): MissingDependencyApi {
  async function getMissingDependencies(): Promise<MissingDependency[]> {
    return bridge.dispatchControl({ command: 'missing.list', params: {} });
  }

  async function relinkMissingDependency(
    assetId: AssetId,
    newPath: string,
  ): Promise<ArrangementMutationResult> {
    return bridge.dispatchControl({ command: 'missing.relink', params: { assetId, newPath } });
  }

  async function disableMissingPlugin(deviceId: DeviceId): Promise<ArrangementMutationResult> {
    return bridge.dispatchControl({ command: 'missing.disable-plugin', params: { deviceId } });
  }

  async function replaceMissingTrackPlugin(
    deviceId: DeviceId,
    newPath: string,
  ): Promise<ArrangementMutationResult> {
    return bridge.dispatchControl({
      command: 'missing.replace-plugin',
      params: { deviceId, newPath },
    });
  }

  return {
    getMissingDependencies,
    relinkMissingDependency,
    disableMissingPlugin,
    replaceMissingTrackPlugin,
  };
}
