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
import { dispatchControl } from '@/native/invoke';

export interface RenderApi {
  listRenders(): Promise<RenderHistoryEntry[]>;
  exportRender(renderId: string, outputPath: string): Promise<RenderExportResult>;
  cleanRender(renderId: string): Promise<RenderDeleteResult>;
  setRenderSettings(settings: RenderSettingsPatch): Promise<ArrangementMutationResult>;
  startRenderJob(options: RenderOptions): Promise<BackgroundJobStatus>;
  startStemRenderJob(params: RenderStemsParams): Promise<BackgroundJobStatus>;
}

async function listRenders() {
  return dispatchControl({ command: 'render.list', params: {} });
}

async function exportRender(renderId: string, outputPath: string) {
  return dispatchControl({ command: 'render.export', params: { renderId, outputPath } });
}

async function cleanRender(renderId: string) {
  return dispatchControl({ command: 'render.delete', params: { renderId } });
}

function setRenderSettings(settings: RenderSettingsPatch) {
  return dispatchControl({ command: 'render.settings.set', params: settings });
}

async function startRenderJob(options: RenderOptions) {
  const job = await dispatchControl({ command: 'render.start', params: { options } });
  if (!job || job.kind !== 'render') throw new Error('Host returned a non-render job');
  return job;
}

async function startStemRenderJob(params: RenderStemsParams) {
  const job = await dispatchControl({ command: 'render.stems', params });
  if (!job || job.kind !== 'renderStems') throw new Error('Host returned a non-stem job');
  return job;
}

export const renderApi: RenderApi = {
  listRenders,
  exportRender,
  cleanRender,
  setRenderSettings,
  startRenderJob,
  startStemRenderJob,
};
