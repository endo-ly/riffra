// @vitest-environment jsdom

import { act, renderHook, waitFor } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { createElement, useEffect, type ReactNode } from 'react';
import { createTestSession, TestSessionProvider } from '@/test/support/session-provider';
import { useSessionActions, useSessionQuery } from '@/session';
import { useSessionRuntime } from '@/session/SessionRuntime';
import type { AudioStatus } from '@/model/generated';
import { createFakeNativeApi, type FakeNativeApi } from '@/test/support/fake-native-api';
import { notify } from '@/shared/notify';
import { useInstrumentPreview } from '@/features/library/hooks/useInstrumentPreview';

function useLibraryHarness(api: FakeNativeApi, hostGeneration = 1, safeMode = false) {
  useSessionRuntime();
  const { host } = useSessionActions();
  useEffect(() => {
    if (hostGeneration === 1) return;
    api.bootstrapState.safeMode = safeMode;
    host.acceptEvent({
      state: {
        ...api.hostConnectionState,
        generation: api.hostConnectionState.generation + hostGeneration - 1,
      },
      bootstrap: api.bootstrapState,
    });
  }, [host, api, hostGeneration, safeMode]);
  const items = useSessionQuery('catalogInstruments').data?.items;
  const preview = useInstrumentPreview();
  return { items: items ?? [], loading: !items, ...preview };
}

function wrapperFor(api: FakeNativeApi, safeMode = false) {
  api.bootstrapState.safeMode = safeMode;
  const session = createTestSession(api);
  return ({ children }: { children: ReactNode }) =>
    createElement(TestSessionProvider, { api, session, children });
}

describe('useInstrumentPreview', () => {
  it('does not start preview in Safe Mode and reloads on host generation changes', async () => {
    const api = createFakeNativeApi();
    const { result, rerender } = renderHook(
      ({ hostGeneration, safeMode }) => useLibraryHarness(api, hostGeneration, safeMode),
      { initialProps: { hostGeneration: 1, safeMode: true }, wrapper: wrapperFor(api, true) },
    );

    await waitFor(() => expect(result.current.loading).toBe(false));
    await act(async () => {
      await result.current.preview(result.current.items[0]!);
    });
    expect(api.calls).not.toContain('previewInstrument');

    rerender({ hostGeneration: 2, safeMode: false });
    await waitFor(() =>
      expect(api.calls.filter((call) => call === 'listInstruments')).toHaveLength(2),
    );
  });

  it('previews a user instrument only when its definition includes a preview', async () => {
    const api = createFakeNativeApi();
    const { result } = renderHook(() => useLibraryHarness(api), { wrapper: wrapperFor(api) });

    await waitFor(() => expect(result.current.loading).toBe(false));
    const previewable = result.current.items.find(
      (item) => item.origin === 'user' && item.preview !== null,
    );
    const unavailable = result.current.items.find(
      (item) => item.origin === 'user' && item.preview === null,
    );
    expect(previewable).toBeDefined();
    expect(unavailable).toBeDefined();

    await act(async () => {
      await result.current.preview(previewable!);
    });
    expect(api.calls).toContain('previewInstrument');
    expect(result.current.previewingId).toBe(previewable!.id);

    const previewCalls = api.calls.filter((call) => call === 'previewInstrument');
    await act(async () => {
      await result.current.preview(unavailable!);
    });
    expect(api.calls.filter((call) => call === 'previewInstrument')).toEqual(previewCalls);
    expect(result.current.previewingId).toBe(previewable!.id);
  });

  it('clears the preview state when native playback finishes naturally', async () => {
    const api = createFakeNativeApi();
    const { result } = renderHook(() => useLibraryHarness(api), { wrapper: wrapperFor(api) });

    await waitFor(() => expect(result.current.loading).toBe(false));
    await act(async () => {
      await result.current.preview(result.current.items[0]!);
    });
    expect(result.current.previewingId).toBe(result.current.items[0]!.id);

    act(() => {
      api.emitAudioStatus({ ...api.audio, previewing: true, instrumentPreviewing: false });
    });

    await waitFor(() => expect(result.current.previewingId).toBeNull());
    expect(api.audio.previewing).toBe(true);
  });

  it('commits the latest preview after the previous preview ends during start', async () => {
    const api = createFakeNativeApi();
    const { result } = renderHook(() => useLibraryHarness(api), { wrapper: wrapperFor(api) });

    await waitFor(() => expect(result.current.loading).toBe(false));
    const first = result.current.items[0];
    const second = result.current.items[1];

    await act(async () => {
      await result.current.preview(first!);
    });
    expect(result.current.previewingId).toBe(first!.id);

    let resolveStart!: (status: AudioStatus) => void;
    const pendingStart = new Promise<AudioStatus>((resolve) => {
      resolveStart = resolve;
    });
    api.setResponse('previewInstrument', () => pendingStart);

    let request: Promise<void> | undefined;
    act(() => {
      request = result.current.preview(second!);
    });
    await waitFor(() => {
      expect(api.calls.filter((call) => call === 'previewInstrument')).toHaveLength(2);
      expect(result.current.previewPendingId).toBe(second!.id);
    });

    await act(async () => {
      await result.current.preview(second!);
    });
    expect(api.calls.filter((call) => call === 'previewInstrument')).toHaveLength(2);

    act(() => {
      api.emitAudioStatus({ ...api.audio, previewing: true, instrumentPreviewing: false });
    });
    expect(result.current.previewingId).toBe(first!.id);

    act(() => {
      resolveStart({ ...api.audio, previewing: true, instrumentPreviewing: true });
    });
    await act(async () => {
      await request;
    });

    expect(result.current.previewingId).toBe(second!.id);
    expect(result.current.previewPendingId).toBeNull();
  });

  it('keeps the current preview when a replacement preview fails', async () => {
    const api = createFakeNativeApi();
    const { result } = renderHook(() => useLibraryHarness(api), { wrapper: wrapperFor(api) });

    await waitFor(() => expect(result.current.loading).toBe(false));
    const first = result.current.items[0];
    const second = result.current.items[1];

    await act(async () => {
      await result.current.preview(first!);
    });
    api.setFailure('previewInstrument', new Error('replacement preview failed'));
    const notifyError = vi.spyOn(notify, 'error').mockImplementation(() => undefined);

    await act(async () => {
      await result.current.preview(second!);
    });

    expect(result.current.previewingId).toBe(first!.id);
    expect(result.current.previewPendingId).toBeNull();
    expect(notifyError).toHaveBeenCalledWith('Preview failed', {
      cause: new Error('replacement preview failed'),
    });
    notifyError.mockRestore();
  });
});
