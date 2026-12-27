import type { AuditionStartParams, AuditionStatus } from '@/model/generated';
import type { HostBridge } from '@/native/invoke';

export interface AuditionApi {
  /** Plays a revision's song in the current work state without committing it. */
  startAudition(params: AuditionStartParams): Promise<AuditionStatus>;
  /** Ends the audition and returns playback to the head revision. */
  stopAudition(): Promise<AuditionStatus>;
}

export function createAuditionApi(bridge: HostBridge): AuditionApi {
  async function startAudition(params: AuditionStartParams): Promise<AuditionStatus> {
    return bridge.dispatchControl({ command: 'audition.start', params });
  }

  async function stopAudition(): Promise<AuditionStatus> {
    return bridge.dispatchControl({ command: 'audition.stop', params: {} });
  }

  return {
    startAudition,
    stopAudition,
  };
}
