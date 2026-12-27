import { afterEach, describe, expect, it, vi } from 'vitest';
import type { RevisionRef } from '@/model/generated';
import { NativeCommandError } from '@/native/invoke';
import { notify } from '@/shared/notify';
import { createFakeNativeApi } from '@/test/support/fake-native-api';
import { createTestSession } from '@/test/support/session-provider';

async function flushUntil(check: () => boolean) {
  for (let index = 0; index < 50; index += 1) {
    if (check()) return;
    await Promise.resolve();
  }
  throw new Error('condition was not reached');
}

afterEach(() => {
  vi.restoreAllMocks();
});

function queuedJob(id: string) {
  return {
    kind: 'audition' as const,
    id,
    state: 'queued' as const,
    progress: null,
    message: 'queued',
    result: null,
  };
}

describe('audition files', () => {
  it('sends the same render request again after reconnecting and returns its job', async () => {
    // Arrange
    const api = createFakeNativeApi();
    const session = createTestSession(api);
    const revisions: RevisionRef[] = [];
    api.setResponse('renderAudition', (params: { revision: RevisionRef }) => {
      revisions.push(params.revision);
      return Promise.resolve(queuedJob(`job:${revisions.length}`));
    });
    const controller = new AbortController();
    const pending = session.actions.auditionFiles.render('head', controller.signal);
    await flushUntil(() => revisions.length === 1);
    await flushUntil(() => session.store.getState().mirror.jobsById['job:1'] !== undefined);

    // Act: the Host connection is replaced while the job is still running.
    const state = {
      ...api.hostConnectionState,
      mode: 'attached' as const,
      generation: api.hostConnectionState.generation + 1,
    };
    session.store.dispatchHostEvent({
      type: 'hostConnectionChanged',
      state,
      bootstrap: { ...api.bootstrapState, hostConnection: state },
      error: null,
    });

    // Assert: the render is requested again and can finish there.
    await flushUntil(() => revisions.length === 2);
    expect(revisions).toEqual(['head', 'head']);
    session.store.dispatchHostEvent({
      type: 'jobStatusChanged',
      status: {
        kind: 'audition',
        id: 'job:2',
        state: 'completed',
        progress: 1,
        message: 'completed',
        result: '/tmp/audition.wav',
      },
    });
    await expect(pending).resolves.toBe('job:2');
  });

  it('reports a host failure instead of waiting when the connection is still ready', async () => {
    // Arrange
    const errorSpy = vi.spyOn(notify, 'error');
    const api = createFakeNativeApi();
    const session = createTestSession(api);
    api.setFailure(
      'renderAudition',
      new NativeCommandError({ code: 'hostUnavailable', message: 'fetch failed' }),
    );

    // Act
    const result = await session.actions.auditionFiles.render('head', new AbortController().signal);

    // Assert
    expect(result).toBeNull();
    expect(errorSpy).toHaveBeenCalledWith(
      'Audition could not be rendered',
      expect.objectContaining({ cause: expect.any(NativeCommandError) }),
    );
  });
});
