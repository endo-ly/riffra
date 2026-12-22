// @vitest-environment jsdom
import { act, cleanup, renderHook } from '@testing-library/react';
import type { ReactNode } from 'react';
import { afterEach, expect, it, vi } from 'vitest';
import { defaultSession } from '@/native/preview/fixtures';
import { useSessionCommand } from '@/session/commands/useSessionCommand';
import { selectBoot, selectSession } from '@/session/mirror/selectors';
import { createFakeNativeApi } from '@/test/support/fake-native-api';
import { createTestSession, TestSessionProvider } from '@/test/support/session-provider';

afterEach(cleanup);

it.each(['unmount', 'target', 'session'] as const)(
  'commits edits after %s changes while suppressing stale UI follow-up',
  async (change) => {
    const projectSession = defaultSession();
    const api = createFakeNativeApi();
    const session = createTestSession(api, { session: projectSession });
    const mirror = () => session.store.getState().mirror;
    const { result, rerender, unmount } = renderHook(({ target }) => useSessionCommand(target), {
      initialProps: { target: 'first' },
      wrapper: ({ children }: { children: ReactNode }) => (
        <TestSessionProvider api={api} session={session}>
          {children}
        </TestSessionProvider>
      ),
    });
    let resolve!: (value: ReturnType<typeof api.mutationResult>) => void;
    const pending = new Promise<ReturnType<typeof api.mutationResult>>((done) => {
      resolve = done;
    });
    const onError = vi.fn();
    let completion!: ReturnType<typeof result.current>;
    act(() => {
      completion = result.current(pending, { onError });
    });
    const edited = structuredClone(projectSession);
    edited.projectName = 'Committed';
    const mutation = {
      ...api.mutationResult(edited),
      projection: { state: 'failed' as const, message: 'Projection failed' },
    };
    if (change === 'unmount') unmount();
    else if (change === 'target') rerender({ target: 'second' });
    else
      act(() => {
        const boot = structuredClone(selectBoot(mirror())!);
        boot.canonical.session.sessionId = 'replacement';
        boot.canonical.sequence = mutation.canonical.sequence + 1;
        session.store.dispatchHostEvent({ type: 'bootstrapped', boot });
      });

    await act(async () => resolve(mutation));

    expect(await completion).toBeNull();
    expect(onError).not.toHaveBeenCalled();
    expect(selectSession(mirror())!.projectName).toBe(change === 'session' ? null : 'Committed');
  },
);
