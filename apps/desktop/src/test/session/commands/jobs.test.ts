import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { BackgroundJobStatus, ScanReport } from '@/model/generated';
import { createJobRunner } from '@/session/commands/jobs';
import { createSessionStore } from '@/session/store';

type ScanJobStatus = Extract<BackgroundJobStatus, { kind: 'scan' }>;

const report: ScanReport = {
  root: 'C:/VST3',
  startedAtMs: 1,
  finishedAtMs: 2,
  plugins: [],
  issues: [],
};

const scan = (id: string, state: ScanJobStatus['state']): ScanJobStatus => ({
  kind: 'scan',
  id,
  state,
  progress: state === 'completed' ? 1 : null,
  message: state === 'failed' ? 'scan failed' : 'scan',
  result: state === 'completed' ? report : null,
});

function deferred<T>() {
  let resolve: (value: T) => void = () => undefined;
  const promise = new Promise<T>((done) => {
    resolve = done;
  });
  return { promise, resolve };
}

const flush = async () => {
  await Promise.resolve();
  await Promise.resolve();
  await Promise.resolve();
};

describe('JobRunner', () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());

  it('resolves a job whose terminal event arrives before the start response', async () => {
    // Arrange
    const store = createSessionStore();
    const runner = createJobRunner({ cancelBackgroundJob: vi.fn() }, store);
    const started = deferred<ScanJobStatus>();
    const onCompleted = vi.fn();
    const onFailed = vi.fn();
    const completed = scan('job:scan:1', 'completed');

    // Act
    const run = runner.run(() => started.promise, onCompleted, onFailed);
    store.dispatchHostEvent({ type: 'jobStatusChanged', status: completed });
    started.resolve(scan('job:scan:1', 'queued'));

    // Assert: the queued response does not overwrite the terminal event
    await expect(run).resolves.toBe(true);
    expect(store.getState().mirror.jobsById[completed.id]).toEqual(completed);
    expect(onCompleted).toHaveBeenCalledWith(report);
    expect(onFailed).not.toHaveBeenCalled();
  });

  it("waits for the expected job and ignores other jobs' and audition terminals", async () => {
    // Arrange
    const store = createSessionStore();
    const runner = createJobRunner({ cancelBackgroundJob: vi.fn() }, store);
    const onCompleted = vi.fn();
    const onFailed = vi.fn();
    const run = runner.run(
      () => Promise.resolve(scan('job:scan:1', 'queued')),
      onCompleted,
      onFailed,
    );
    let settled = false;
    void run.then(() => {
      settled = true;
    });
    await flush();

    // Act
    store.dispatchHostEvent({
      type: 'jobStatusChanged',
      status: scan('job:scan:other', 'completed'),
    });
    store.dispatchHostEvent({
      type: 'jobStatusChanged',
      status: {
        kind: 'audition',
        id: 'job:audition:1',
        state: 'completed',
        progress: 1,
        message: '',
        result: 'audition.wav',
      },
    });
    await flush();

    // Assert
    expect(settled).toBe(false);
    store.dispatchHostEvent({
      type: 'jobStatusChanged',
      status: scan('job:scan:1', 'failed'),
    });
    await expect(run).resolves.toBe(false);
    expect(onCompleted).not.toHaveBeenCalled();
    expect(onFailed).toHaveBeenCalledWith('scan failed');
  });

  it('cancels the foreground job', async () => {
    // Arrange
    const store = createSessionStore();
    const cancelBackgroundJob = vi.fn().mockResolvedValue(null);
    const runner = createJobRunner({ cancelBackgroundJob }, store);
    const run = runner.run(() => Promise.resolve(scan('job:scan:1', 'queued')), vi.fn(), vi.fn());
    await flush();

    // Act
    await runner.cancel();

    // Assert
    expect(cancelBackgroundJob).toHaveBeenCalledWith('job:scan:1');
    store.dispatchHostEvent({
      type: 'jobStatusChanged',
      status: scan('job:scan:1', 'completed'),
    });
    await expect(run).resolves.toBe(true);
  });

  it('clears the foreground job 500ms after completion', async () => {
    // Arrange
    const store = createSessionStore();
    const runner = createJobRunner({ cancelBackgroundJob: vi.fn() }, store);
    const run = runner.run(() => Promise.resolve(scan('job:scan:1', 'queued')), vi.fn(), vi.fn());
    await flush();
    store.dispatchHostEvent({
      type: 'jobStatusChanged',
      status: scan('job:scan:1', 'completed'),
    });
    await expect(run).resolves.toBe(true);

    // Act / Assert
    await vi.advanceTimersByTimeAsync(499);
    expect(store.getState().mirror.foregroundJobId).toBe('job:scan:1');
    await vi.advanceTimersByTimeAsync(1);
    expect(store.getState().mirror.foregroundJobId).toBeNull();
  });

  it('does not let an old Host timer clear a job on the new Host', async () => {
    // Arrange
    const store = createSessionStore();
    const runner = createJobRunner({ cancelBackgroundJob: vi.fn() }, store);
    const run = runner.run(() => Promise.resolve(scan('job:scan:1', 'queued')), vi.fn(), vi.fn());
    await flush();
    store.dispatchHostEvent({
      type: 'jobStatusChanged',
      status: scan('job:scan:1', 'completed'),
    });
    await expect(run).resolves.toBe(true);
    const mirror = store.getState().mirror;
    store.dispatchHostEvent({
      type: 'hostConnectionChanged',
      state: { ...mirror.hostConnection, generation: mirror.hostConnection.generation + 1 },
      bootstrap: null,
      error: null,
    });
    store.dispatchHostEvent({ type: 'foregroundJobChanged', jobId: 'job:scan:1' });

    // Act
    await vi.advanceTimersByTimeAsync(500);

    // Assert
    expect(store.getState().mirror.foregroundJobId).toBe('job:scan:1');
  });
});
