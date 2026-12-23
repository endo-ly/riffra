import type { JobState } from '@/model/generated';

/** Whether a job can no longer change state. */
export function isTerminalJobState(state: JobState): boolean {
  return state === 'completed' || state === 'failed' || state === 'cancelled';
}
