import type { BackgroundJobStatus } from '@/model/generated';
import { isTerminalJobState } from '@/model/job-state';
import type { NativeApi } from '@/native/native-api';
import { errorText } from '@/shared/errors';
import { notify } from '@/shared/notify';
import type { HostScope } from '../mirror/types';
import type { SessionStore } from '../store';

/** Runs one user-started job at a time, followed through the Host's job events. */
export function createJobRunner(api: Pick<NativeApi, 'cancelBackgroundJob'>, store: SessionStore) {
  let starting = false;
  const mirror = () => store.getState().mirror;

  /** Resolves to the terminal status of a job, or `null` once its Host is gone. */
  const finished = (jobId: string, hostScope: HostScope) =>
    new Promise<BackgroundJobStatus | null>((resolve) => {
      let unsubscribe: (() => void) | null = null;
      const check = () => {
        const current = mirror();
        const status = current.jobsById[jobId];
        const gone = current.hostScope !== hostScope;
        if (!gone && !(status && isTerminalJobState(status.state))) return false;
        unsubscribe?.();
        resolve(gone ? null : (status ?? null));
        return true;
      };
      if (!check()) unsubscribe = store.subscribe(check);
    });

  return {
    async run<J extends Exclude<BackgroundJobStatus, { kind: 'audition' }>>(
      start: () => Promise<J>,
      onCompleted: (result: NonNullable<J['result']>) => void,
      onFailed: (message: string, cause?: unknown) => void,
    ): Promise<boolean> {
      const { foregroundJobId, jobsById, hostScope } = mirror();
      const foreground = foregroundJobId ? jobsById[foregroundJobId] : undefined;
      if (starting || (foreground && !isTerminalJobState(foreground.state))) return false;
      starting = true;
      let started: J;
      try {
        started = await start();
      } catch (error) {
        if (mirror().hostScope === hostScope) onFailed(errorText(error), error);
        return false;
      } finally {
        starting = false;
      }
      if (mirror().hostScope !== hostScope) return false;
      // An event may already report a later state than the start response.
      if (!mirror().jobsById[started.id])
        store.dispatchHostEvent({ type: 'jobStatusChanged', status: started });
      store.dispatchHostEvent({ type: 'foregroundJobChanged', jobId: started.id });
      const status = await finished(started.id, hostScope);
      if (!status) return false;
      setTimeout(() => {
        if (mirror().hostScope === hostScope && mirror().foregroundJobId === status.id)
          store.dispatchHostEvent({ type: 'foregroundJobChanged', jobId: null });
      }, 500);
      if (status.state === 'cancelled') return false;
      if (status.state !== 'completed' || status.result == null) {
        onFailed(
          status.state === 'completed'
            ? 'Background job completed without a result.'
            : status.message,
        );
        return false;
      }
      onCompleted(status.result as NonNullable<J['result']>);
      return true;
    },
    async cancel(): Promise<void> {
      const { foregroundJobId } = mirror();
      if (!foregroundJobId) return;
      try {
        await api.cancelBackgroundJob(foregroundJobId);
      } catch (error) {
        notify.error('Cancel failed', { cause: error });
      }
    },
  };
}
