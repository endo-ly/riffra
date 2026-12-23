import { selectBoot } from '@/session/mirror/selectors';
import { asClipId, asTrackId } from '@/model/ids';
// @vitest-environment jsdom
import { act, cleanup, renderHook } from '@testing-library/react';
import { afterEach, expect, it, vi } from 'vitest';
import type { MidiClip } from '@/model/generated';
import { defaultSession } from '@/native/preview/fixtures';
import { createFakeNativeApi } from '@/test/support/fake-native-api';
import { TestSessionProvider, createTestSession } from '@/test/support/session-provider';
import { useNoteEditing } from '@/features/midi-editor/hooks/useNoteEditing';
afterEach(cleanup);
it.each(['clip', 'host', 'session'] as const)(
  'ignores note selection results after changing %s scope',
  async (scope) => {
    const api = createFakeNativeApi();
    const session = defaultSession();
    const testSession = createTestSession(api);
    const clip: MidiClip = {
      id: asClipId('a'),
      trackId: asTrackId('t'),
      name: 'a',
      startTick: 0,
      durationTicks: 960,
      notes: [],
      events: [],
      instrumentControlEvents: [],
      muted: false,
      loopEnabled: false,
    };
    const { result, rerender } = renderHook(
      ({ edited }: { edited: MidiClip }) =>
        useNoteEditing({
          clip: edited,
          snap: 'off',
          snapTicks: 0,
          beatTicks: 960,
          timebase: session.arrangement.timebase,
          pixelsPerTick: 0.1,
          rowHeight: 12,
          velocity: 96,
          onVelocityChange: vi.fn(),
          placeTick: (tick) => tick,
          playheadTickRef: { current: 0 },
          auditionNote: vi.fn(),
          onClearTransient: vi.fn(),
        }),
      {
        initialProps: { edited: clip },
        wrapper: ({ children }) => (
          <TestSessionProvider api={api} session={testSession}>
            {children}
          </TestSessionProvider>
        ),
      },
    );
    let resolve!: (value: ReturnType<typeof api.mutationResult>) => void;
    act(() => {
      void result.current.selectAddedNotes(
        new Promise((done) => {
          resolve = done;
        }),
      );
    });

    if (scope === 'clip') {
      rerender({ edited: { ...clip, id: asClipId('b') } });
      rerender({ edited: clip });
    } else if (scope === 'host') {
      act(() => {
        const { mirror } = testSession.store.getState();
        testSession.store.dispatchHostEvent({
          type: 'hostConnectionChanged',
          state: { ...mirror.hostConnection, generation: mirror.hostConnection.generation + 1 },
          bootstrap: selectBoot(mirror),
          error: null,
        });
      });
    } else {
      act(() => {
        const boot = selectBoot(testSession.store.getState().mirror)!;
        testSession.store.dispatchHostEvent({
          type: 'bootstrapped',
          boot: {
            ...boot,
            canonical: {
              ...boot.canonical,
              session: { ...boot.canonical.session, sessionId: 'another-session' },
            },
          },
        });
      });
    }
    act(() => result.current.setSelectedNoteIds(['current-selection']));
    const next = api.mutationResult(session);
    next.createdEntityIds.midiNotes = ['from-earlier-visit'];
    await act(async () => resolve(next));

    expect(result.current.selectedNoteIds).toEqual(['current-selection']);
  },
);
