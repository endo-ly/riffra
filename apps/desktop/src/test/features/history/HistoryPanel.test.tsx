import { selectBoot } from '@/session/mirror/selectors';
import { asTrackId } from '@/model/ids';
// @vitest-environment jsdom
import '@testing-library/jest-dom/vitest';
import { act, cleanup, fireEvent, screen, waitFor, within } from '@testing-library/react';
import { useRef } from 'react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { WorkspaceLowerArea } from '@/app/workspace/WorkspaceLowerArea';
import { HistoryPanel } from '@/features/history/HistoryPanel';
import type { useLivePlay } from '@/features/live-input/hooks/useLivePlay';
import type { HistoryDiff, HistoryList, RevisionMeta } from '@/model/generated';
import { canonicalState, defaultHistory, defaultSession } from '@/native/preview/fixtures';
import { createFakeNativeApi } from '@/test/support/fake-native-api';
import { createTestSession, renderWithSession } from '@/test/support/session-provider';

afterEach(cleanup);

function rev(number: number, origin: RevisionMeta['origin']): RevisionMeta {
  return { number, createdAtMs: 1_700_000_000_000 + number * 60_000, origin, action: 'edit' };
}

function Harness() {
  const workspaceRef = useRef<HTMLElement | null>(null);
  const play = {
    computerKeyboardActive: false,
    toggleComputerKeyboard: vi.fn(),
    triggerNote: vi.fn(),
    releaseNote: vi.fn(),
    releaseAll: vi.fn(),
  } as unknown as ReturnType<typeof useLivePlay>;
  return (
    <WorkspaceLowerArea play={play} workspaceRef={workspaceRef} onOpenMixdown={() => undefined} />
  );
}

describe('HistoryPanel and WorkspaceLowerArea tab', () => {
  it('shows unread indicator, expands runs, displays diffs, and restores non-current versions', async () => {
    // Arrange
    const session = defaultSession();
    session.arrangement.tracks = [
      {
        id: asTrackId('track:bass'),
        name: 'Bass',
        kind: 'instrument',
        gainDb: 0,
        pan: 0,
        panLaw: 'equalPower',
        externalAudioSourceTrackIds: [],
        effects: [],
      },
    ];
    const agent5 = rev(5, 'agent');
    const entries = [rev(1, 'scoreFile'), rev(2, 'person'), rev(3, 'agent'), rev(4, 'agent')];
    const list: HistoryList = { entries: [...entries, agent5], head: 5, scoreBase: entries[0]! };
    const diffRange = { startTick: 8 * 3840, endTick: 12 * 3840 };
    const groupDiff: HistoryDiff = {
      from: entries[1]!,
      to: agent5,
      ppq: 960,
      changes: [],
      groups: [
        {
          trackId: asTrackId('track:bass'),
          range: diffRange,
          changes: [],
          notesAdded: 0,
          notesRemoved: 0,
          notesModified: 2,
        },
      ],
    };
    const singleDiff: HistoryDiff = {
      from: entries[0]!,
      to: entries[1]!,
      ppq: 960,
      changes: [
        {
          subject: { kind: 'track', trackId: asTrackId('track:bass'), name: 'Bass' },
          kind: 'modified',
          fields: [{ field: 'gainDb', before: -6, after: -4 }],
          range: { startTick: 0, endTick: 4 * 3840 },
        },
      ],
      groups: [
        {
          trackId: asTrackId('track:bass'),
          range: { startTick: 0, endTick: 4 * 3840 },
          changes: [0],
          notesAdded: 0,
          notesRemoved: 0,
          notesModified: 0,
        },
      ],
    };

    const api = createFakeNativeApi({
      bootstrapState: {
        canonical: canonicalState(
          session,
          undefined,
          defaultHistory({ head: entries[3], scoreBase: entries[0] }),
        ),
      },
    });
    api.setResponse('listHistory', list);
    api.setResponse('diffHistory', (params: { from: unknown; to: number }) =>
      params.to === 5 ? groupDiff : singleDiff,
    );
    const testSession = createTestSession(api, {
      session,
      history: defaultHistory({ head: entries[3], scoreBase: entries[0] }),
    });

    // Simulate an agent revision arriving while History tab is closed
    testSession.store.dispatchHostEvent({
      type: 'canonicalChanged',
      canonical: {
        ...selectBoot(testSession.store.getState().mirror)!.canonical,
        sequence: 1,
        history: defaultHistory({ head: agent5, scoreBase: entries[0] }),
      },
    });

    renderWithSession(<Harness />, { api, session: testSession });

    // Assert: History tab is last and shows unread dot before opening
    const tabs = screen.getAllByRole('tab');
    expect(tabs.map((tab) => tab.textContent?.trim())).toEqual([
      'MIDI',
      'Devices',
      'Mixer',
      'Play',
      'History',
    ]);
    const historyTab = screen.getByRole('tab', { name: /History/ });
    expect(within(historyTab).getByLabelText('Unread revisions')).toBeInTheDocument();

    // Act: open History tab
    fireEvent.click(historyTab);
    await waitFor(() => expect(screen.getByText('#2 → #5')).toBeInTheDocument());
    expect(within(historyTab).queryByLabelText('Unread revisions')).not.toBeInTheDocument();

    // Assert: Current run is collapsed, Restore is hidden for Current row
    expect(screen.getByText('Current')).toBeInTheDocument();
    expect(screen.queryByText('Not in score.yaml')).not.toBeInTheDocument();
    expect(screen.getByText('Bass')).toBeInTheDocument();
    expect(screen.getByText('Bars 9–12')).toBeInTheDocument();
    expect(screen.getByText('2 changed')).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Restore this version' })).not.toBeInTheDocument();

    // Act: expand collapsed Agent run (3 revisions)
    fireEvent.click(screen.getByRole('button', { name: 'Expand 3 Agent revisions' }));
    expect(screen.getByRole('button', { name: 'Collapse 3 Agent revisions' })).toBeInTheDocument();

    // Act: select a non-current revision (You) and restore it
    fireEvent.click(screen.getByRole('button', { name: /You/ }));
    await waitFor(() => expect(screen.getByText('Gain −6 → −4 dB')).toBeInTheDocument());
    const restoreButton = screen.getByRole('button', { name: 'Restore this version' });
    fireEvent.click(restoreButton);
    await waitFor(() => expect(api.calls).toContain('restoreHistory'));
  });

  it('lists the changes not in score.yaml against the score base and listens to them', async () => {
    // Arrange
    const session = defaultSession();
    const entries = [rev(1, 'person'), rev(2, 'scoreFile'), rev(3, 'agent'), rev(4, 'person')];
    const list: HistoryList = { entries, head: 4, scoreBase: entries[1]! };
    const unreflectedDiff: HistoryDiff = {
      from: entries[1]!,
      to: entries[3]!,
      ppq: 960,
      changes: [],
      groups: [
        {
          trackId: null,
          range: { startTick: 0, endTick: 2 * 3840 },
          changes: [],
          notesAdded: 2,
          notesRemoved: 0,
          notesModified: 0,
        },
      ],
    };
    const diffHistory = vi.fn(async (params: { from: unknown }): Promise<HistoryDiff> =>
      params.from === 'scoreBase'
        ? unreflectedDiff
        : { ...unreflectedDiff, from: entries[2]!, groups: [] },
    );
    const history = defaultHistory({ head: entries[3], scoreBase: entries[1], unreflected: true });
    const api = createFakeNativeApi();
    api.setResponse('listHistory', list);
    api.setResponse('diffHistory', diffHistory);
    const testSession = createTestSession(api, { session, history });

    renderWithSession(<HistoryPanel />, { api, session: testSession });
    await waitFor(() => expect(screen.getByText('Current')).toBeInTheDocument());

    // Assert: the row stands at the top of the list
    const listItems = within(screen.getByRole('list', { name: 'Revision list' })).getAllByRole(
      'listitem',
    );
    expect(listItems[0]).toHaveTextContent('Not in score.yaml');

    // Act: select the row
    fireEvent.click(within(listItems[0]!).getByRole('button', { name: 'Not in score.yaml' }));

    // Assert: the changes from the score base to the head are shown and can be heard
    await waitFor(() => expect(screen.getByText('2 added')).toBeInTheDocument());
    expect(diffHistory).toHaveBeenLastCalledWith({ from: 'scoreBase', to: 4 });
    expect(screen.getByRole('button', { name: 'Listen' })).toBeInTheDocument();

    // Act: a rebuild brings the changes into the Score file and advances the head
    const rebuilt = rev(5, 'scoreFile');
    api.setResponse('listHistory', { entries: [...entries, rebuilt], head: 5, scoreBase: rebuilt });
    act(() => {
      const canonical = selectBoot(testSession.store.getState().mirror)!.canonical;
      testSession.store.dispatchHostEvent({
        type: 'canonicalChanged',
        canonical: {
          ...canonical,
          sequence: canonical.sequence + 1,
          history: defaultHistory({ head: rebuilt, scoreBase: rebuilt }),
        },
      });
    });

    // Assert: the selection follows the new head row instead of the old head
    await waitFor(() =>
      expect(testSession.store.getState().view.historyUi.selectedRowId).toBe('rev:5'),
    );
    expect(screen.queryByText('Not in score.yaml')).not.toBeInTheDocument();
  });

  it('compares the selected change with the version before it', async () => {
    // Arrange: session PPQ 960, diff PPQ 480 -> the same bars 5–6 in session ticks
    const session = defaultSession();
    const entries = [rev(1, 'person'), rev(2, 'agent')];
    const list: HistoryList = { entries, head: 2, scoreBase: null };
    const diff: HistoryDiff = {
      from: entries[0]!,
      to: entries[1]!,
      ppq: 480,
      changes: [],
      groups: [
        {
          trackId: null,
          range: { startTick: 4 * 1920, endTick: 6 * 1920 },
          changes: [],
          notesAdded: 0,
          notesRemoved: 0,
          notesModified: 0,
        },
      ],
    };
    const range = { startTick: 4 * 3840, endTick: 6 * 3840 };
    const api = createFakeNativeApi({
      bootstrapState: {
        canonical: canonicalState(session, undefined, defaultHistory({ head: entries[1] })),
      },
    });
    const loopSpy = vi.spyOn(api, 'updateTimelineLoopRange');
    const seekSpy = vi.spyOn(api, 'seekTimeline');
    const playSpy = vi.spyOn(api, 'playTimeline');
    const startSpy = vi.spyOn(api, 'startAudition').mockImplementation(async () => {
      const status = {
        state: 'preparing',
        revision: 1,
        range,
        jobId: 'job:audition',
      } as const;
      api.emitAuditionStatus(status);
      return status;
    });
    const stopSpy = vi.spyOn(api, 'stopAudition').mockImplementation(async () => {
      api.emitAuditionStatus({ state: 'idle' });
      return { state: 'idle' };
    });
    api.setResponse('listHistory', list);
    api.setResponse('diffHistory', diff);
    const testSession = createTestSession(api, {
      session,
      history: defaultHistory({ head: entries[1] }),
    });
    testSession.actions.workspace.toggleLowerView('history');

    api.onAuditionStatusChanged((status) =>
      testSession.store.dispatchHostEvent({ type: 'auditionChanged', status }),
    );

    renderWithSession(<Harness />, { api, session: testSession });
    await waitFor(() => expect(screen.getByText('Bars 5–6')).toBeInTheDocument());

    // Act: Compare sets the loop range and plays the current version
    fireEvent.click(screen.getByRole('button', { name: 'Compare' }));

    // Assert: the switch appears with the diff's from revision and Now in front
    const before = await screen.findByRole('button', { name: 'Before (#1)' });
    const now = screen.getByRole('button', { name: 'Now' });
    expect(before).toHaveAttribute('aria-pressed', 'false');
    expect(now).toHaveAttribute('aria-pressed', 'true');
    await waitFor(() => expect(playSpy).toHaveBeenCalledTimes(1));
    expect(loopSpy).toHaveBeenCalledWith(true, '5:1', '7:1');
    expect(seekSpy).toHaveBeenCalledWith(range.startTick);

    // Act: Before auditions the previous revision
    fireEvent.click(before);

    // Assert: it asks the Host for the previous revision and waits for the render
    await waitFor(() => expect(startSpy).toHaveBeenCalledWith({ revision: 1, range }));
    await waitFor(() => expect(before).toHaveTextContent('Preparing…'));
    expect(before).toBeDisabled();
    expect(before).toHaveAttribute('aria-pressed', 'true');
    expect(now).toHaveAttribute('aria-pressed', 'false');

    // Act: Now ends the audition
    fireEvent.click(now);

    // Assert: the Host returns to the head revision and the switch follows it
    await waitFor(() => expect(stopSpy).toHaveBeenCalledTimes(1));
    await waitFor(() => expect(now).toHaveAttribute('aria-pressed', 'true'));
    expect(before).toHaveAttribute('aria-pressed', 'false');
    expect(before).toBeEnabled();
  });

  it('sets loop range, seeks to start, and plays when Listen is clicked without deselecting', async () => {
    // Arrange: session PPQ 960, diff PPQ 480 -> bars 5–6 in diff PPQ (4*1920..6*1920) = bars 5–6 in session PPQ (4*3840..6*3840)
    const session = defaultSession();
    const entries = [rev(1, 'person'), rev(2, 'agent')];
    const list: HistoryList = { entries, head: 2, scoreBase: null };
    const diff: HistoryDiff = {
      from: entries[0]!,
      to: entries[1]!,
      ppq: 480,
      changes: [],
      groups: [
        {
          trackId: null,
          range: { startTick: 4 * 1920, endTick: 6 * 1920 },
          changes: [],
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
    const loopSpy = vi.spyOn(api, 'updateTimelineLoopRange');
    const seekSpy = vi.spyOn(api, 'seekTimeline');
    const playSpy = vi.spyOn(api, 'playTimeline');
    api.setResponse('listHistory', list);
    api.setResponse('diffHistory', diff);
    const testSession = createTestSession(api, {
      session,
      history: defaultHistory({ head: entries[1] }),
    });
    testSession.actions.workspace.toggleLowerView('history');

    renderWithSession(<Harness />, { api, session: testSession });
    await waitFor(() => expect(screen.getByText('Bars 5–6')).toBeInTheDocument());

    // Act: select the group first, then click Listen
    const groupButton = screen.getByRole('button', { name: /Bars 5–6/ });
    fireEvent.click(groupButton);
    expect(groupButton).toHaveAttribute('aria-pressed', 'true');
    expect(testSession.store.getState().view.historyUi.selectedGroupIndex).toBe(0);

    fireEvent.click(screen.getByRole('button', { name: 'Listen' }));

    // Assert: loop -> seek -> play in sequence and group remains selected
    await waitFor(() => expect(playSpy).toHaveBeenCalledTimes(1));
    expect(loopSpy).toHaveBeenCalledWith(true, '5:1', '7:1');
    expect(seekSpy).toHaveBeenCalledWith(4 * 3840);
    expect(api.calls.slice(-3)).toEqual([
      'updateTimelineLoopRange',
      'seekTimeline',
      'playTimeline',
    ]);
    expect(testSession.store.getState().view.historyUi.selectedGroupIndex).toBe(0);
    expect(groupButton).toHaveAttribute('aria-pressed', 'true');
  });
});
