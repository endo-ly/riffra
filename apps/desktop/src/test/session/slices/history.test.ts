// @vitest-environment jsdom
import { waitFor } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import type { HistoryDiff, HistoryList, RevisionMeta } from '@/model/generated';
import { defaultHistory } from '@/native/preview/fixtures';
import { createFakeNativeApi } from '@/test/support/fake-native-api';
import { createTestSessionStore } from '@/test/support/session-provider';

function rev(number: number, origin: RevisionMeta['origin']): RevisionMeta {
  return { number, createdAtMs: 1_700_000_000_000 + number * 1000, origin, action: 'edit' };
}

describe('history slice', () => {
  it('sets unread dot on non-person revisions when closed and clears it on open', () => {
    // Arrange
    const api = createFakeNativeApi();
    const store = createTestSessionStore(api);
    const base = store.getState().project.boot!.canonical;

    // Act: person revision keeps unread false
    store.getState().project.acceptCanonical({
      ...base,
      sequence: 1,
      history: defaultHistory({ head: rev(2, 'person') }),
    });
    expect(store.getState().history.hasUnreadRevisions).toBe(false);

    // Act: agent revision while History tab is closed sets unread true
    store.getState().project.acceptCanonical({
      ...base,
      sequence: 2,
      history: defaultHistory({ head: rev(3, 'agent') }),
    });
    expect(store.getState().history.hasUnreadRevisions).toBe(true);

    // Act: opening History clears unread and switching away clears selected group
    store.getState().workspace.toggleLowerView('history');
    expect(store.getState().history.hasUnreadRevisions).toBe(false);

    store.getState().history.selectGroup(0);
    expect(store.getState().history.selectedGroupIndex).toBe(0);

    // Act: new scoreFile revision while History is open does not mark unread
    store.getState().project.acceptCanonical({
      ...base,
      sequence: 3,
      history: defaultHistory({ head: rev(4, 'scoreFile') }),
    });
    expect(store.getState().history.hasUnreadRevisions).toBe(false);

    store.getState().workspace.toggleLowerView('mixer');
    expect(store.getState().history.selectedGroupIndex).toBeNull();

    // Act: undoing back to an earlier agent revision does not mark unread
    store.getState().project.acceptCanonical({
      ...base,
      sequence: 4,
      history: defaultHistory({ head: rev(3, 'agent') }),
    });
    expect(store.getState().history.hasUnreadRevisions).toBe(false);
  });

  it('caches diffs by (from, to) and skips diff fetch on the initial revision or when deferred', async () => {
    // Arrange
    const entries = [rev(1, 'person'), rev(2, 'agent'), rev(3, 'agent')];
    const list: HistoryList = { entries, head: 3, scoreBase: null };
    const api = createFakeNativeApi();
    const diffSpy = vi.fn(async (params: { from: unknown; to: number }): Promise<HistoryDiff> => ({
      from: entries[0],
      to: entries[params.to - 1],
      ppq: 960,
      changes: [],
      groups: [],
    }));
    api.setResponse('listHistory', list);
    api.setResponse('diffHistory', diffSpy);
    const store = createTestSessionStore(api);

    // Act: background refresh skips diff until requested
    await store.getState().history.refreshList({ loadDiff: false });
    expect(diffSpy).toHaveBeenCalledTimes(0);

    // Act: opening History loads the selected collapsed run:2 (from 1 to 3)
    store.getState().history.ensureSelectedDiff();
    await waitFor(() => expect(diffSpy).toHaveBeenCalledTimes(1));
    expect(diffSpy).toHaveBeenLastCalledWith({ from: 1, to: 3 });

    // Act: expand run:2, select rev:2, then rev:1 (no previous), then re-select rev:2 (cached)
    store.getState().history.toggleRun('run:2');
    await waitFor(() => expect(diffSpy).toHaveBeenCalledTimes(2));
    expect(diffSpy).toHaveBeenLastCalledWith({ from: 'previous', to: 3 });

    store.getState().history.selectRow('rev:2');
    await waitFor(() => expect(diffSpy).toHaveBeenCalledTimes(3));
    expect(diffSpy).toHaveBeenLastCalledWith({ from: 'previous', to: 2 });

    store.getState().history.selectRow('rev:1');
    expect(diffSpy).toHaveBeenCalledTimes(3);

    store.getState().history.selectRow('rev:2');
    expect(diffSpy).toHaveBeenCalledTimes(3);
  });
});
