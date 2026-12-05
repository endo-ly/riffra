// @vitest-environment jsdom

import '@testing-library/jest-dom/vitest';
import { cleanup, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { Origin, ScoreSyncState } from '@/model/generated';
import { defaultHistory } from '@/native/preview/fixtures';
import { ScoreSyncNotice } from '@/features/project/ScoreSyncNotice';
import { createFakeNativeApi } from '@/test/support/fake-native-api';
import { createTestSessionStore, renderWithSession } from '@/test/support/session-provider';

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
  const store = createTestSessionStore(api, {
    history: defaultHistory({
      head: { number: 2, createdAtMs: 0, origin, action: 'project.rebuild-score' },
    }),
  });
  renderWithSession(<ScoreSyncNotice />, { api, store });
  return api;
}

describe('ScoreSyncNotice', () => {
  it('reports an unreflected Project and calls the command behind each action', async () => {
    // Arrange
    const api = renderNotice('unreflected', 'scoreFile');
    const restore = vi.spyOn(api, 'restoreScore');
    const rebuild = vi.spyOn(api, 'rebuildScore');
    const user = userEvent.setup();

    // Act
    await user.click(screen.getByRole('button', { name: 'Restore score.yaml' }));
    await waitFor(() => expect(restore).toHaveBeenCalledOnce());
    await user.click(screen.getByRole('button', { name: 'Rebuild from score.yaml' }));

    // Assert
    expect(
      screen.getByRole('status', { name: 'Project differs from score.yaml' }),
    ).toHaveTextContent('Changes in the Project are not in the Score file.');
    expect(rebuild).toHaveBeenCalledExactlyOnceWith(undefined, {});
  });

  it('keeps Rebuild from score.yaml as the only action for a held file', () => {
    // Arrange
    renderNotice('held', 'scoreFile');

    // Assert
    expect(screen.getByRole('status', { name: 'score.yaml changed' })).toHaveTextContent(
      'Rebuilding waits until the Project matches the Score file.',
    );
    expect(screen.getByRole('button', { name: 'Rebuild from score.yaml' })).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Restore score.yaml' })).not.toBeInTheDocument();
  });

  it('offers no Restore score.yaml while the Project head is not from the Score', () => {
    // Arrange
    renderNotice('unreflected', 'person');

    // Assert
    expect(screen.getByRole('button', { name: 'Rebuild from score.yaml' })).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Restore score.yaml' })).not.toBeInTheDocument();
  });
});
