import type { AuditionStartParams, AuditionStatus } from '@/model/generated';
import { dispatchControl } from '@/native/invoke';

export interface AuditionApi {
  /** Plays a revision's song in the current work state without committing it. */
  startAudition(params: AuditionStartParams): Promise<AuditionStatus>;
  /** Ends the audition and returns playback to the head revision. */
  stopAudition(): Promise<AuditionStatus>;
}

async function startAudition(params: AuditionStartParams): Promise<AuditionStatus> {
  return dispatchControl({ command: 'audition.start', params });
}

async function stopAudition(): Promise<AuditionStatus> {
  return dispatchControl({ command: 'audition.stop', params: {} });
}

export const auditionApi: AuditionApi = {
  startAudition,
  stopAudition,
};
