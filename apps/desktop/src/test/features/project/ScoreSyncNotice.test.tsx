// @vitest-environment jsdom

import '@testing-library/jest-dom/vitest';
import { cleanup, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { Origin, ScoreSyncState } from '@/model/generated';
import { defaultHistory } from '@/native/preview/fixtures';
import { UNREFLECTED_ROW_ID } from '@/model/revision-rows';
import { ScoreSyncNotice } from '@/features/project/ScoreSyncNotice';
import { createFakeNativeApi } from '@/test/support/fake-native-api';
import { createTestSession, renderWithSession } from '@/test/support/session-provider';

afterEach(cleanup);

const projectId = '01900000-0000-7000-8000-000000000001';
const scorePath = 'C:\\Scores\\song.score.yaml';

function renderNotice(state: ScoreSyncState, origin: Origin) {
  const api = createFakeNativeApi({
    bootstrapState: { scoreSync: { state, projectId, path: scorePath } },
  });
  api.setResponse('rebuildScore', () => ({
    projectId,
    changed: false,
    yamlChanged: false,
    linkChanged: false,
    sequence: 0,
    path: scorePath,
    diagnostics: [],
  }));
  api.setResponse('restoreScore', () => ({ path: scorePath, revision: 2 }));
  const testSession = createTestSession(api, {
    history: defaultHistory({
      head: { number: 2, createdAtMs: 0, origin, action: 'project.rebuild-score' },
    }),
  });
  renderWithSession(<ScoreSyncNotice />, { api, session: testSession });
  return { api, session: testSession };
}

describe('ScoreSyncNotice', () => {
  it('reports unreflected changes and shows them in the History tab', async () => {
    // Arrange
    const { api, session: testSession } = renderNotice('unreflected', 'scoreFile');
    const restore = vi.spyOn(api, 'restoreScore');
    const user = userEvent.setup();

    // Assert
    expect(screen.getByRole('status', { name: 'Changes not in score.yaml' })).toHaveTextContent(
      'Ask your agent to bring these changes into the Score.',
    );
    expect(screen.getByRole('button', { name: 'Rebuild from score.yaml' })).toBeInTheDocument();

    // Act
    await user.click(screen.getByRole('button', { name: 'Restore score.yaml' }));
    await user.click(screen.getByRole('button', { name: 'Show changes' }));

    // Assert
    await waitFor(() => expect(restore).toHaveBeenCalledOnce());
    expect(testSession.store.getState().view.workspace.lower.view).toBe('history');
    expect(testSession.store.getState().view.historyUi.selectedRowId).toBe(UNREFLECTED_ROW_ID);
  });

  it('discards changes not in score.yaml only after the rebuild is confirmed', async () => {
    // Arrange
    const { api } = renderNotice('unreflected', 'person');
    const rebuild = vi.spyOn(api, 'rebuildScore');
    const user = userEvent.setup();

    // Act: cancel
    await user.click(screen.getByRole('button', { name: 'Rebuild from score.yaml' }));
    const dialog = screen.getByRole('dialog', { name: 'Discard changes not in score.yaml?' });
    expect(dialog).toHaveTextContent('They stay in the history and can be restored.');
    await user.click(within(dialog).getByRole('button', { name: 'Cancel' }));

    // Assert
    expect(rebuild).not.toHaveBeenCalled();
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();

    // Act: confirm
    await user.click(screen.getByRole('button', { name: 'Rebuild from score.yaml' }));
    await user.click(within(screen.getByRole('dialog')).getByRole('button', { name: 'Rebuild' }));

    // Assert
    await waitFor(() => expect(rebuild).toHaveBeenCalledExactlyOnceWith(undefined, {}));
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
  });

  it('asks for the History tab on a held file and offers no Restore score.yaml', async () => {
    // Arrange
    const { session: testSession } = renderNotice('held', 'scoreFile');
    const user = userEvent.setup();

    // Assert
    expect(screen.getByRole('status', { name: 'score.yaml changed' })).toHaveTextContent(
      'Rebuilding waits until the Project changes are in the Score.',
    );
    expect(screen.getByRole('button', { name: 'Rebuild from score.yaml' })).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Restore score.yaml' })).not.toBeInTheDocument();

    // Act
    await user.click(screen.getByRole('button', { name: 'Show changes' }));

    // Assert
    expect(testSession.store.getState().view.workspace.lower.view).toBe('history');
  });

  it('offers no Restore score.yaml while the Project head is not from the Score', () => {
    // Arrange
    renderNotice('unreflected', 'person');

    // Assert
    expect(screen.getByRole('button', { name: 'Rebuild from score.yaml' })).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Restore score.yaml' })).not.toBeInTheDocument();
  });
});
