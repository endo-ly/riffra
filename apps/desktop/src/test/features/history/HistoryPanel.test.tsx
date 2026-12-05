// @vitest-environment jsdom
import '@testing-library/jest-dom/vitest';
import { cleanup, fireEvent, screen, waitFor, within } from '@testing-library/react';
import { useRef } from 'react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { WorkspaceLowerArea } from '@/app/workspace/WorkspaceLowerArea';
import type { useLivePlay } from '@/features/live-input/hooks/useLivePlay';
import type { HistoryDiff, HistoryList, RevisionMeta } from '@/model/generated';
import { canonicalState, defaultHistory, defaultSession } from '@/native/preview/fixtures';
import { createFakeNativeApi } from '@/test/support/fake-native-api';
import { createTestSessionStore, renderWithSession } from '@/test/support/session-provider';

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
  return <WorkspaceLowerArea play={play} workspaceRef={workspaceRef} />;
}

describe('HistoryPanel and WorkspaceLowerArea tab', () => {
  it('shows unread indicator, expands runs, displays diffs, and restores non-current versions', async () => {
    // Arrange
    const session = defaultSession();
    session.arrangement.tracks = [
      {
        id: 'track:bass',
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
    const list: HistoryList = { entries: [...entries, agent5], head: 5, scoreBase: entries[0] };
    const diffRange = { startTick: 8 * 3840, endTick: 12 * 3840 };
    const groupDiff: HistoryDiff = {
      from: entries[1],
      to: agent5,
      ppq: 960,
      changes: [],
      groups: [
        {
          trackId: 'track:bass',
          range: diffRange,
          changes: [],
          notesAdded: 0,
          notesRemoved: 0,
          notesModified: 2,
        },
      ],
    };
    const singleDiff: HistoryDiff = {
      from: entries[0],
      to: entries[1],
      ppq: 960,
      changes: [
        {
          subject: { kind: 'track', trackId: 'track:bass', name: 'Bass' },
          kind: 'modified',
          fields: [{ field: 'gainDb', before: -6, after: -4 }],
          range: { startTick: 0, endTick: 4 * 3840 },
        },
      ],
      groups: [
        {
          trackId: 'track:bass',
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
    const store = createTestSessionStore(api, {
      session,
      history: defaultHistory({ head: entries[3], scoreBase: entries[0] }),
    });

    // Simulate an agent revision arriving while History tab is closed
    store.getState().project.acceptCanonical({
      ...store.getState().project.boot!.canonical,
      sequence: 1,
      history: defaultHistory({ head: agent5, scoreBase: entries[0] }),
    });

    renderWithSession(<Harness />, { api, store });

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
});
