// @vitest-environment jsdom

import { waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';
import type { RuntimeProjectionStatus } from '@/model/generated';
import { bindSessionRuntime } from '@/session/runtime';
import { createSession } from '@/session/session-context';
import { createFakeNativeApi, type FakeNativeApi } from '@/test/support/fake-native-api';

function status(overrides: Partial<RuntimeProjectionStatus> = {}): RuntimeProjectionStatus {
  return {
    state: 'queued',
    audition: false,
    operationId: 2,
    runningOperationId: 2,
    targetProjectionSequence: 2,
    targetSessionRevision: 3,
    preparedSessionRevision: null,
    activeProjectionSequence: 1,
    activeSessionRevision: 2,
    activeDiagnostics: null,
    runtimeGeneration: 1,
    audioEnvironmentRevision: 1,
    targetAudioEnvironmentRevision: 1,
    preparedAudioEnvironmentRevision: null,
    activeAudioEnvironmentRevision: null,
    queuedAtMs: 1,
    startedAtMs: null,
    completedAtMs: null,
    lastNativeResponseAtMs: null,
    discardedPreparationCount: 0,
    lastError: null,
    lastErrorCode: null,
    ...overrides,
  };
}

let unbind: (() => void) | undefined;
afterEach(() => {
  unbind?.();
  unbind = undefined;
});

async function setup() {
  const api = createFakeNativeApi();
  const { session, mirror } = await bind(api);
  return { api, session, mirror };
}

async function bind(api: FakeNativeApi) {
  const session = createSession(api);
  const mirror = () => session.store.getState().mirror;
  unbind = bindSessionRuntime(session);
  await waitFor(() => expect(mirror().hostConnection.generation).toBeGreaterThan(0));
  return { session, mirror };
}

describe('runtime projection', () => {
  it('keeps the app-level status synchronized with asynchronous projection events', async () => {
    // Arrange
    const { api, mirror } = await setup();
    const failed = status({
      state: 'failed',
      lastError: 'native rejected',
      lastErrorCode: 'nativeRejected',
    });

    // Act
    api.emitRuntimeProjectionStatus(failed);

    // Assert
    await waitFor(() => expect(mirror().runtimeProjection).toEqual(failed));
    expect(mirror().runtimeProjectionFailure).toBe('Audio preparation failed: native rejected');
  });

  it('surfaces native projection preparation details', async () => {
    // Arrange
    const { api, mirror } = await setup();
    const detail =
      'native runtime rejected operation `timeline`: schema_version: unsupported schema_version 5, expected 6.';

    // Act
    api.emitRuntimeProjectionStatus(
      status({ state: 'failed', lastError: detail, lastErrorCode: 'timeline' }),
    );

    // Assert
    await waitFor(() =>
      expect(mirror().runtimeProjectionFailure).toBe(`Audio preparation failed: ${detail}`),
    );
  });

  it('does not let an initial status fetch overwrite a newer event', async () => {
    // Arrange
    const api = createFakeNativeApi();
    let resolveInitial!: (value: RuntimeProjectionStatus) => void;
    api.setResponse(
      'getRuntimeProjectionStatus',
      new Promise<RuntimeProjectionStatus>((resolve) => {
        resolveInitial = resolve;
      }),
    );
    const { mirror } = await bind(api);
    const active = status({
      state: 'active',
      runningOperationId: null,
      activeProjectionSequence: 2,
      completedAtMs: 2,
    });

    // Act
    api.emitRuntimeProjectionStatus(active);
    await waitFor(() => expect(mirror().runtimeProjection).toEqual(active));
    resolveInitial(status({ operationId: active.operationId }));

    // Assert
    expect(mirror().runtimeProjection).toEqual(active);
  });

  it('replaces a failed status with the active status returned by retry', async () => {
    // Arrange
    const api = createFakeNativeApi();
    const active = status({
      state: 'active',
      runningOperationId: null,
      activeProjectionSequence: 2,
      completedAtMs: 2,
    });
    api.emitRuntimeProjectionStatus(
      status({ state: 'failed', lastError: 'native rejected', lastErrorCode: 'nativeRejected' }),
    );
    api.setResponse('retryRuntimeProjection', active);
    const { session, mirror } = await bind(api);
    await waitFor(() => expect(mirror().runtimeProjectionFailure).not.toBeNull());

    // Act
    await session.actions.runtime.retryProjection();

    // Assert
    expect(mirror().runtimeProjection).toEqual(active);
    expect(mirror().runtimeProjectionFailure).toBeNull();
  });

  it('keeps the failure visible when the retry command fails', async () => {
    // Arrange
    const api = createFakeNativeApi();
    const failed = status({
      state: 'failed',
      lastError: 'native rejected',
      lastErrorCode: 'nativeRejected',
    });
    api.emitRuntimeProjectionStatus(failed);
    api.setFailure('retryRuntimeProjection', new Error('retry unavailable'));
    const { session, mirror } = await bind(api);
    await waitFor(() =>
      expect(mirror().runtimeProjectionFailure).toBe('Audio preparation failed: native rejected'),
    );

    // Act
    await session.actions.runtime.retryProjection();

    // Assert
    expect(mirror().runtimeProjection.state).toBe('failed');
    expect(mirror().runtimeProjection.lastError).toBeNull();
    expect(mirror().runtimeProjectionFailure).toBe(
      'Audio preparation failed. The previous playback state remains available.',
    );
  });

  it('clears a projection failure while the next projection is loading', async () => {
    // Arrange
    const api = createFakeNativeApi();
    api.emitRuntimeProjectionStatus(
      status({ state: 'failed', lastError: 'native rejected', lastErrorCode: 'nativeRejected' }),
    );
    const { mirror } = await bind(api);
    await waitFor(() =>
      expect(mirror().runtimeProjectionFailure).toBe('Audio preparation failed: native rejected'),
    );

    // Act
    const queued = status({ operationId: 3, targetProjectionSequence: 3 });
    api.emitRuntimeProjectionStatus(queued);
    await waitFor(() => expect(mirror().runtimeProjection).toEqual(queued));

    // Assert
    expect(mirror().runtimeProjectionFailure).toBeNull();
    api.emitRuntimeProjectionStatus(
      status({
        state: 'active',
        operationId: 3,
        runningOperationId: null,
        activeProjectionSequence: 3,
        completedAtMs: 3,
      }),
    );
    await waitFor(() => expect(mirror().runtimeProjectionFailure).toBeNull());
  });

  it('treats a timeline busy code as loading rather than a user failure', async () => {
    // Arrange
    const { api, mirror } = await setup();

    // Act
    api.emitRuntimeProjectionStatus(
      status({
        state: 'failed',
        lastError: 'native timeline detail',
        lastErrorCode: 'timelineBusy',
      }),
    );

    // Assert
    await waitFor(() => expect(mirror().runtimeProjection.state).toBe('queued'));
    expect(mirror().runtimeProjection.lastErrorCode).toBe('timelineBusy');
    expect(mirror().runtimeProjectionFailure).toBeNull();
  });

  it('allows only one retry request and exposes retrying while it is pending', async () => {
    // Arrange
    const api = createFakeNativeApi();
    api.emitRuntimeProjectionStatus(
      status({ state: 'failed', lastError: 'native rejected', lastErrorCode: 'nativeRejected' }),
    );
    let resolveRetry!: (value: RuntimeProjectionStatus) => void;
    api.setResponse(
      'retryRuntimeProjection',
      new Promise<RuntimeProjectionStatus>((resolve) => {
        resolveRetry = resolve;
      }),
    );
    const { session, mirror } = await bind(api);
    await waitFor(() => expect(mirror().runtimeProjectionFailure).not.toBeNull());

    // Act
    const firstRetry = session.actions.runtime.retryProjection();
    void session.actions.runtime.retryProjection();

    // Assert
    expect(mirror().projectionRetrying).toBe(true);
    expect(api.calls.filter((call) => call === 'retryRuntimeProjection')).toHaveLength(1);
    expect(mirror().runtimeProjectionFailure).toBeNull();
    resolveRetry(
      status({
        state: 'active',
        operationId: 3,
        runningOperationId: null,
        activeProjectionSequence: 3,
        completedAtMs: 3,
      }),
    );
    await firstRetry;
    expect(mirror().projectionRetrying).toBe(false);
    expect(mirror().runtimeProjectionFailure).toBeNull();
  });
});
