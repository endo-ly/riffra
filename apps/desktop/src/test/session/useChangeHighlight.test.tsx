import { asTrackId, asClipId } from '@/model/ids';
// @vitest-environment jsdom
import { act, cleanup, renderHook, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';
import { matchMidiClipChangeHighlight, useChangeHighlight } from '@/session';
import type { HistoryDiff, HistoryList, MidiClip, RevisionMeta } from '@/model/generated';
import { canonicalState, defaultHistory, defaultSession } from '@/native/preview/fixtures';
import { createFakeNativeApi } from '@/test/support/fake-native-api';
import { createTestSession, TestSessionProvider } from '@/test/support/session-provider';
import { loadHistory } from '@/test/support/load-history';

afterEach(cleanup);

function rev(number: number, origin: RevisionMeta['origin']): RevisionMeta {
  return { number, createdAtMs: 1_700_000_000_000 + number * 1000, origin, action: 'edit' };
}

describe('useChangeHighlight', () => {
  it('derives lane vs ruler highlight, rescales PPQ, and clears on deselect or leaving History', async () => {
    // Arrange: session PPQ is 960 while diff PPQ is 480
    const session = defaultSession();
    const entries = [rev(1, 'person'), rev(2, 'agent')];
    const list: HistoryList = { entries, head: 2, scoreBase: null };
    const diff: HistoryDiff = {
      from: entries[0]!,
      to: entries[1]!,
      ppq: 480,
      changes: [
        {
          subject: {
            kind: 'note',
            trackId: asTrackId('track:bass'),
            before: null,
            after: { startTick: 1920, durationTicks: 240, pitch: 48, velocity: 100, channel: 0 },
          },
          kind: 'added',
          fields: [],
          range: { startTick: 1920, endTick: 3840 },
        },
        {
          subject: {
            kind: 'note',
            trackId: asTrackId('track:bass'),
            before: { startTick: 2160, durationTicks: 240, pitch: 50, velocity: 90, channel: 0 },
            after: { startTick: 2400, durationTicks: 240, pitch: 50, velocity: 90, channel: 0 },
          },
          kind: 'modified',
          fields: [{ field: 'startTick', before: 2160, after: 2400 }],
          range: { startTick: 1920, endTick: 3840 },
        },
        {
          subject: {
            kind: 'note',
            trackId: asTrackId('track:bass'),
            before: { startTick: 2880, durationTicks: 240, pitch: 52, velocity: 80, channel: 0 },
            after: { startTick: 2880, durationTicks: 240, pitch: 52, velocity: 110, channel: 0 },
          },
          kind: 'modified',
          fields: [{ field: 'velocity', before: 80, after: 110 }],
          range: { startTick: 1920, endTick: 3840 },
        },
        {
          subject: {
            kind: 'note',
            trackId: asTrackId('track:bass'),
            before: { startTick: 3120, durationTicks: 120, pitch: 55, velocity: 96, channel: 0 },
            after: null,
          },
          kind: 'removed',
          fields: [],
          range: { startTick: 1920, endTick: 3840 },
        },
        {
          subject: { kind: 'timebase' },
          kind: 'modified',
          fields: [{ field: 'tempoChanges', before: [], after: [] }],
          range: { startTick: 3840, endTick: 5760 },
        },
      ],
      groups: [
        {
          trackId: asTrackId('track:bass'),
          range: { startTick: 1920, endTick: 3840 },
          changes: [0, 1, 2, 3],
          notesAdded: 1,
          notesRemoved: 1,
          notesModified: 2,
        },
        {
          trackId: null,
          range: { startTick: 3840, endTick: 5760 },
          changes: [4],
          notesAdded: 0,
          notesRemoved: 0,
          notesModified: 0,
        },
      ],
    };

    const api = createFakeNativeApi({
      bootstrapState: {
        canonical: canonicalState(session, undefined, defaultHistory({ head: entries[1] })),
      },
    });
    api.setResponse('listHistory', list);
    api.setResponse('diffHistory', diff);
    const testSession = createTestSession(api, {
      session,
      history: defaultHistory({ head: entries[1] }),
    });
    await loadHistory(testSession);
    testSession.actions.workspace.toggleLowerView('history');

    const { result } = renderHook(() => useChangeHighlight(), {
      wrapper: ({ children }) => (
        <TestSessionProvider api={api} session={testSession}>
          {children}
        </TestSessionProvider>
      ),
    });

    // Act & Assert: track group produces lane highlight and rescaled note outlines
    act(() => testSession.actions.history.selectGroup(0));
    await waitFor(() =>
      expect(result.current).toEqual({
        trackId: 'track:bass',
        range: { startTick: 3840, endTick: 7680 },
        afterNotes: [
          { startTick: 3840, durationTicks: 480, pitch: 48, velocity: 100, channel: 0 },
          { startTick: 4800, durationTicks: 480, pitch: 50, velocity: 90, channel: 0 },
          { startTick: 5760, durationTicks: 480, pitch: 52, velocity: 110, channel: 0 },
        ],
        beforeNotes: [
          { startTick: 4320, durationTicks: 480, pitch: 50, velocity: 90, channel: 0 },
          { startTick: 6240, durationTicks: 240, pitch: 55, velocity: 96, channel: 0 },
        ],
      }),
    );

    // Act & Assert: song-level group produces ruler highlight (trackId null)
    act(() => testSession.actions.history.selectGroup(1));
    expect(result.current).toEqual({
      trackId: null,
      range: { startTick: 7680, endTick: 11520 },
      afterNotes: [],
      beforeNotes: [],
    });

    // Act & Assert: deselect clears highlight
    act(() => testSession.actions.history.selectGroup(null));
    expect(result.current).toBeNull();

    // Act & Assert: highlight persists when switching to MIDI editor, clears on other tabs or collapse
    act(() => testSession.actions.history.selectGroup(0));
    expect(result.current).not.toBeNull();
    act(() => testSession.actions.workspace.toggleLowerView('midiEditor'));
    expect(result.current).not.toBeNull();
    act(() => testSession.actions.workspace.setLowerCollapsed(true));
    expect(result.current).toBeNull();

    act(() => {
      testSession.actions.workspace.setLowerCollapsed(false);
      testSession.actions.workspace.toggleLowerView('history');
      testSession.actions.history.selectGroup(0);
    });
    expect(result.current).not.toBeNull();
    act(() => testSession.actions.workspace.toggleLowerView('mixer'));
    expect(result.current).toBeNull();
  });

  it('matches clip-relative after notes and before ghost notes only for the highlighted track', () => {
    // Arrange
    const highlight = {
      trackId: asTrackId('track:bass'),
      range: { startTick: 3840, endTick: 7680 },
      afterNotes: [
        { startTick: 4080, durationTicks: 480, pitch: 48, velocity: 100, channel: 0 },
        { startTick: 8000, durationTicks: 480, pitch: 50, velocity: 100, channel: 0 },
      ],
      beforeNotes: [
        { startTick: 4320, durationTicks: 480, pitch: 50, velocity: 90, channel: 0 },
        { startTick: 100, durationTicks: 240, pitch: 45, velocity: 90, channel: 0 },
      ],
    };
    const bassClip: MidiClip = {
      id: asClipId('clip:bass'),
      name: 'Bass',
      trackId: asTrackId('track:bass'),
      startTick: 3840,
      durationTicks: 3840,
      notes: [
        {
          id: 'note:match',
          note: 48,
          startTick: 240,
          durationTicks: 480,
          velocity: 100,
          channel: 0,
        },
        {
          id: 'note:other',
          note: 52,
          startTick: 960,
          durationTicks: 480,
          velocity: 100,
          channel: 0,
        },
      ],
      events: [],
      instrumentControlEvents: [],
      muted: false,
      loopEnabled: false,
    };
    const otherTrackClip: MidiClip = {
      ...bassClip,
      id: asClipId('clip:lead'),
      trackId: asTrackId('track:lead'),
    };

    // Act
    const matched = matchMidiClipChangeHighlight(highlight, bassClip);
    const unmatched = matchMidiClipChangeHighlight(highlight, otherTrackClip);

    // Assert
    expect([...matched.highlightedNoteIds]).toEqual(['note:match']);
    expect(matched.beforeNotes).toEqual([
      { key: '480:50:480:0', startTick: 480, durationTicks: 480, pitch: 50 },
    ]);
    expect([...unmatched.highlightedNoteIds]).toEqual([]);
    expect(unmatched.beforeNotes).toEqual([]);
  });
});
