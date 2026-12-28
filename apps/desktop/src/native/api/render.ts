import type {
  ArrangementMutationResult,
  BackgroundJobStatus,
  RenderDeleteResult,
  RenderExportResult,
  RenderHistoryEntry,
  RenderOptions,
  RenderSettingsPatch,
  RenderStemsParams,
} from '@/model/generated';
import type { HostBridge } from '@/native/invoke';

export interface RenderApi {
  listRenders(): Promise<RenderHistoryEntry[]>;
  exportRender(renderId: string, outputPath: string): Promise<RenderExportResult>;
  cleanRender(renderId: string): Promise<RenderDeleteResult>;
  setRenderSettings(settings: RenderSettingsPatch): Promise<ArrangementMutationResult>;
  startRenderJob(
    options: RenderOptions,
    allowStaleScore?: boolean,
  ): Promise<Extract<BackgroundJobStatus, { kind: 'render' }>>;
  startStemRenderJob(
    params: RenderStemsParams,
  ): Promise<Extract<BackgroundJobStatus, { kind: 'renderStems' }>>;
}

export function createRenderApi(bridge: HostBridge): RenderApi {
  async function listRenders() {
    return bridge.dispatchControl({ command: 'render.list', params: {} });
  }

  async function exportRender(renderId: string, outputPath: string) {
    return bridge.dispatchControl({ command: 'render.export', params: { renderId, outputPath } });
  }

  async function cleanRender(renderId: string) {
    return bridge.dispatchControl({ command: 'render.delete', params: { renderId } });
  }

  function setRenderSettings(settings: RenderSettingsPatch) {
    return bridge.dispatchControl({ command: 'render.settings.set', params: settings });
  }

  async function startRenderJob(options: RenderOptions, allowStaleScore = false) {
    const job = await bridge.dispatchControl({
      command: 'render.start',
      params: { options, allowStaleScore },
    });
    if (!job || job.kind !== 'render') throw new Error('Host returned a non-render job');
    return job;
  }

  async function startStemRenderJob(params: RenderStemsParams) {
    const job = await bridge.dispatchControl({ command: 'render.stems', params });
    if (!job || job.kind !== 'renderStems') throw new Error('Host returned a non-stem job');
    return job;
  }

  return {
    listRenders,
    exportRender,
    cleanRender,
    setRenderSettings,
    startRenderJob,
    startStemRenderJob,
  };
}
