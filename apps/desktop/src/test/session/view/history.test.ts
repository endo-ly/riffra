// @vitest-environment jsdom
import { describe, expect, it } from 'vitest';
import type { RevisionMeta } from '@/model/generated';
import { defaultHistory } from '@/native/preview/fixtures';
import { selectCanonical } from '@/session/mirror/selectors';
import { createFakeNativeApi } from '@/test/support/fake-native-api';
import { createTestSession } from '@/test/support/session-provider';

function rev(number: number, origin: RevisionMeta['origin']): RevisionMeta {
  return { number, createdAtMs: 1_700_000_000_000 + number * 1000, origin, action: 'edit' };
}

describe('history view', () => {
  it('sets unread dot on non-person revisions when closed and clears it on open', () => {
    // Arrange
    const { store, actions } = createTestSession(createFakeNativeApi());
    const base = selectCanonical(store.getState().mirror)!;
    const historyUi = () => store.getState().view.historyUi;
    const advance = (step: number, head: RevisionMeta) =>
      store.dispatchHostEvent({
        type: 'canonicalChanged',
        canonical: { ...base, sequence: base.sequence + step, history: defaultHistory({ head }) },
      });

    // Act: person revision keeps unread false
    advance(1, rev(2, 'person'));
    expect(historyUi().hasUnreadRevisions).toBe(false);

    // Act: agent revision while History tab is closed sets unread true
    advance(2, rev(3, 'agent'));
    expect(historyUi().hasUnreadRevisions).toBe(true);

    // Act: opening History clears unread and switching away clears selected group
    actions.workspace.toggleLowerView('history');
    expect(historyUi().hasUnreadRevisions).toBe(false);

    actions.history.selectGroup(0);
    expect(historyUi().selectedGroupIndex).toBe(0);

    // Act: new scoreFile revision while History is open does not mark unread
    advance(3, rev(4, 'scoreFile'));
    expect(historyUi().hasUnreadRevisions).toBe(false);

    actions.workspace.toggleLowerView('mixer');
    expect(historyUi().selectedGroupIndex).toBeNull();

    // Act: undoing back to an earlier agent revision does not mark unread
    advance(4, rev(3, 'agent'));
    expect(historyUi().hasUnreadRevisions).toBe(false);
  });
});
