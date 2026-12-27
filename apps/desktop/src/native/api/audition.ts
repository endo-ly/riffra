import type {
  AuditionRenderParams,
  AuditionStartParams,
  AuditionStatus,
  BackgroundJobStatus,
} from '@/model/generated';
import type { HostBridge } from '@/native/invoke';

type AuditionJobStatus = Extract<BackgroundJobStatus, { kind: 'audition' }>;

export interface AuditionApi {
  /** Plays a revision's song in the current work state without committing it. */
  startAudition(params: AuditionStartParams): Promise<AuditionStatus>;
  /** Ends the audition and returns playback to the head revision. */
  stopAudition(): Promise<AuditionStatus>;
  /** Renders a revision to an audition file without touching playback. */
  renderAudition(params: AuditionRenderParams): Promise<AuditionJobStatus>;
}

export function createAuditionApi(bridge: HostBridge): AuditionApi {
  async function startAudition(params: AuditionStartParams): Promise<AuditionStatus> {
    return bridge.dispatchControl({ command: 'audition.start', params });
  }

  async function stopAudition(): Promise<AuditionStatus> {
    return bridge.dispatchControl({ command: 'audition.stop', params: {} });
  }

  async function renderAudition(params: AuditionRenderParams): Promise<AuditionJobStatus> {
    const job = await bridge.dispatchControl({ command: 'audition.render', params });
    if (job?.kind !== 'audition') {
      throw new Error('Host returned a non-audition job for audition.render');
    }
    return job;
  }

  return {
    startAudition,
    stopAudition,
    renderAudition,
  };
}
