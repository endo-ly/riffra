type ScanJobStatus = Extract<BackgroundJobStatus, { kind: 'scan' }>;

import type { BackgroundJobStatus } from '@/model/generated';

import type { HostBridge } from '@/native/invoke';

export interface JobApi {
  startScanJob(path?: string): Promise<ScanJobStatus>;
  cancelBackgroundJob(id: string): Promise<BackgroundJobStatus | null>;
}

export function createJobApi(bridge: HostBridge): JobApi {
  async function startScanJob(path?: string): Promise<ScanJobStatus> {
    const job = await bridge.dispatchControl({
      command: 'plugin.scan.start',
      params: { path: path ?? null },
    });
    if (job?.kind !== 'scan') throw new Error('Host returned a non-scan job for plugin.scan.start');
    return job;
  }

  async function cancelBackgroundJob(id: string): Promise<BackgroundJobStatus | null> {
    return bridge.dispatchControl({ command: 'job.cancel', params: { id } });
  }

  return {
    startScanJob,
    cancelBackgroundJob,
  };
}
