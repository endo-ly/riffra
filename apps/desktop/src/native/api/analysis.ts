import type { AssetId, AudioAnalysis } from '@/model/generated';
import type { HostBridge } from '@/native/invoke';

export interface AnalysisApi {
  analyzeAsset(assetId: AssetId): Promise<AudioAnalysis>;
}

export function createAnalysisApi(bridge: HostBridge): AnalysisApi {
  async function analyzeAsset(assetId: AssetId): Promise<AudioAnalysis> {
    return bridge.dispatchControl({ command: 'analysis.inspect', params: { assetId, path: null } });
  }

  return {
    analyzeAsset,
  };
}
