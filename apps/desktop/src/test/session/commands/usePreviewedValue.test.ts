import { createElement, type ReactNode } from 'react';
import { createTestSession, TestSessionProvider } from '@/test/support/session-provider';
// @vitest-environment jsdom

import { act, renderHook, waitFor } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import type { ArrangementMutationResult, ClientCanonicalState } from '@/model/generated';
import type { CreativeSession } from '@/model/generated';
import { canonicalState, defaultSession } from '@/native/preview/fixtures';
import { createFakeNativeApi, type FakeNativeApi } from '@/test/support/fake-native-api';
import { usePreviewedValue } from '@/session/commands/usePreviewedValue';

function mutationResult(canonical: ClientCanonicalState): ArrangementMutationResult {
  return { canonical, createdEntityIds: {}, projection: { state: 'notRequired' } };
}

function renderMasterValue(
  api: FakeNativeApi,
  options: {
    session?: CreativeSession;
    apply?: (canonical: ClientCanonicalState) => void;
    onError?: (message: string) => void;
  } = {},
) {
  const session = options.session ?? defaultSession();
  const testSession = createTestSession(api, { session, applyCanonical: options.apply });
  const rendered = renderHook(
    () =>
      usePreviewedValue({
        value: session.settings.masterDb,
        sessionId: session.sessionId,
        target: 'master:gainDb',
        read: (canonical) => canonical.session.settings.masterDb,
        submit: (value) => api.setMasterGainDb(value),
        preview: (value) => api.previewMasterGainDb(value),
        onError: options.onError,
      }),
    {
      wrapper: ({ children }: { children: ReactNode }) =>
        createElement(TestSessionProvider, { api, session: testSession, children }),
    },
  );
  return { ...rendered, store: testSession.store };
}

describe('usePreviewedValue', () => {
  it('keeps the latest canonical value when an earlier commit response arrives', async () => {
    const initial = defaultSession();
    const latest = structuredClone(initial);
    latest.settings.masterDb = -10;
    const stale = structuredClone(initial);
    stale.settings.masterDb = -6;
    let resolveCommit!: (result: ArrangementMutationResult) => void;
    const api = createFakeNativeApi({
      responses: {
        previewMasterGainDb: () => undefined,
        setMasterGainDb: () =>
          new Promise<ArrangementMutationResult>((resolve) => (resolveCommit = resolve)),
      },
    });
    const setMasterGainDb = vi.spyOn(api, 'setMasterGainDb');
    vi.spyOn(api, 'previewMasterGainDb');
    const onError = vi.fn();
    const { result, store } = renderMasterValue(api, { session: initial, onError });

    let commit!: Promise<void>;
    act(() => {
      result.current.begin();
      result.current.change(-6);
      commit = result.current.commit(-6);
    });
    await waitFor(() => expect(setMasterGainDb).toHaveBeenCalledOnce());
    // A newer canonical reaches the store while the older commit is in flight.
    act(() => {
      store.dispatchHostEvent({
        type: 'canonicalChanged',
        canonical: { ...canonicalState(latest), sequence: 2 },
      });
    });
    await act(async () => {
      resolveCommit({
        ...mutationResult({ ...canonicalState(stale), sequence: 1 }),
        projection: { state: 'failed', message: 'projection failed' },
      });
      await commit;
    });

    expect(result.current.value).toBe(-10);
    expect(api.previewMasterGainDb).toHaveBeenLastCalledWith(-10);
    expect(onError).not.toHaveBeenCalled();
  });

  it('does not commit pointerup or blur after an operation is canceled', async () => {
    const api = createFakeNativeApi({
      responses: {
        previewMasterGainDb: () => undefined,
        setMasterGainDb: () => api.mutationResult(defaultSession()),
      },
    });
    const setMasterGainDb = vi.spyOn(api, 'setMasterGainDb');
    const { result } = renderMasterValue(api);

    await act(async () => {
      result.current.begin();
      result.current.change(-6);
      result.current.cancel();
      await result.current.commit(-6);
      await result.current.commit(-6);
    });

    expect(setMasterGainDb).not.toHaveBeenCalled();
    expect(result.current.value).toBe(0);
  });

  it('previews the canonical value again when the runtime projection fails', async () => {
    const session = defaultSession();
    const committed = structuredClone(session);
    committed.settings.masterDb = -6;
    const api = createFakeNativeApi({
      responses: {
        previewMasterGainDb: () => undefined,
        setMasterGainDb: () => ({
          ...api.mutationResult(committed),
          projection: { state: 'failed', message: 'projection failed' },
        }),
      },
    });
    const setMasterGainDb = vi.spyOn(api, 'setMasterGainDb');
    const previewMasterGainDb = vi.spyOn(api, 'previewMasterGainDb');
    const { result } = renderMasterValue(api, { session, onError: vi.fn() });

    await act(async () => {
      result.current.begin();
      result.current.change(-6);
      await result.current.commit(-6);
    });

    expect(setMasterGainDb).toHaveBeenCalledOnce();
    expect(previewMasterGainDb).toHaveBeenCalledTimes(2);
    expect(previewMasterGainDb).toHaveBeenLastCalledWith(-6);
    expect(result.current.value).toBe(-6);
  });

  it('restores the canonical runtime preview when disabled mid-drag or unmounted', async () => {
    vi.useFakeTimers();
    try {
      const session = defaultSession();
      session.settings.masterDb = -2;
      const api = createFakeNativeApi({
        responses: {
          previewMasterGainDb: () => undefined,
          setMasterGainDb: () => api.mutationResult(session),
        },
      });
      const preview = vi.spyOn(api, 'previewMasterGainDb');
      const testSession = createTestSession(api, { session });
      const { result, rerender, unmount } = renderHook(
        ({ disabled }: { disabled: boolean }) =>
          usePreviewedValue({
            value: session.settings.masterDb,
            sessionId: session.sessionId,
            target: 'master:gainDb',
            submit: (value) => api.setMasterGainDb(value),
            preview: (value) => api.previewMasterGainDb(value),
            disabled,
          }),
        {
          initialProps: { disabled: false },
          wrapper: ({ children }: { children: ReactNode }) =>
            createElement(TestSessionProvider, { api, session: testSession, children }),
        },
      );

      act(() => {
        result.current.begin();
        result.current.change(-12);
        vi.advanceTimersByTime(50);
      });
      await act(async () => {
        await Promise.resolve();
      });
      expect(preview).toHaveBeenLastCalledWith(-12);

      // Becoming disabled mid-drag restores the canonical value to the runtime.
      rerender({ disabled: true });
      await act(async () => {
        await Promise.resolve();
      });
      expect(preview).toHaveBeenLastCalledWith(-2);

      // Re-enabling, previewing, and unmounting also restores the canonical value.
      rerender({ disabled: false });
      act(() => {
        result.current.begin();
        result.current.change(-9);
        vi.advanceTimersByTime(50);
      });
      await act(async () => {
        await Promise.resolve();
      });
      expect(preview).toHaveBeenLastCalledWith(-9);

      unmount();
      await act(async () => {
        await Promise.resolve();
      });
      expect(preview).toHaveBeenLastCalledWith(-2);
    } finally {
      vi.useRealTimers();
    }
  });
});
