import type { BackgroundJobStatus, RevisionRef } from '@/model/generated';
import { HostConnectionChangedError, NativeCommandError, logNativeError } from '@/native/invoke';
import type { NativeApi } from '@/native/native-api';
import { notify } from '@/shared/notify';
import { selectHostReady } from '../mirror/selectors';
import type { SessionStore } from '../store';
import { until } from '../until';
import { waitForJob } from './jobs';

type AuditionJob = Extract<BackgroundJobStatus, { kind: 'audition' }>;

/** Renders audition files into Host files while the request stays alive. */
export function createAuditionFileActions(
  api: Pick<NativeApi, 'renderAudition' | 'cancelBackgroundJob'>,
  store: SessionStore,
) {
  const mirror = () => store.getState().mirror;
  const cancelJob = (jobId: string) => {
    void api.cancelBackgroundJob(jobId).catch(logNativeError('cancelBackgroundJob'));
  };

  async function render(revision: RevisionRef, signal: AbortSignal): Promise<string | null> {
    const projectId = mirror().projectScope.projectId;
    while (!signal.aborted) {
      if (mirror().projectScope.projectId !== projectId) return null;
      const hostScope = mirror().hostScope;
      const waitForReconnect = () =>
        until(
          store,
          (state) => (state.hostScope !== hostScope && selectHostReady(state) ? true : undefined),
          signal,
        );
      let job: AuditionJob;
      try {
        job = await api.renderAudition({ revision });
      } catch (error) {
        if (signal.aborted) return null;
        const current = mirror();
        const connected = selectHostReady(current) && current.hostScope === hostScope;
        const disconnected =
          error instanceof HostConnectionChangedError ||
          (error instanceof NativeCommandError && error.code === 'hostUnavailable' && !connected);
        if (!disconnected) {
          notify.error('Audition could not be rendered', { cause: error });
          return null;
        }
        if (!(await waitForReconnect())) return null;
        continue;
      }
      if (signal.aborted || mirror().projectScope.projectId !== projectId) {
        cancelJob(job.id);
        return null;
      }
      if (!mirror().jobsById[job.id]) {
        store.dispatchHostEvent({ type: 'jobStatusChanged', status: job });
      }
      const status = await waitForJob(store, job.id, hostScope, signal);
      if (signal.aborted) {
        cancelJob(job.id);
        return null;
      }
      if (status === null) {
        if (!(await waitForReconnect())) return null;
        continue;
      }
      if (status.state === 'cancelled') return null;
      if (status.state !== 'completed' || status.result == null) {
        notify.error('Audition could not be rendered', {
          cause:
            status.state === 'completed'
              ? 'Background job completed without a result.'
              : status.message,
        });
        return null;
      }
      if (mirror().projectScope.projectId !== projectId) return null;
      return status.id;
    }
    return null;
  }

  return { render };
}
