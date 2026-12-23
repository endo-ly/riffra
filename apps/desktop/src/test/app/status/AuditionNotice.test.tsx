// @vitest-environment jsdom
import '@testing-library/jest-dom/vitest';
import { act, cleanup, fireEvent, screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';
import { NoticeBar } from '@/app/status/NoticeBar';
import { createFakeNativeApi } from '@/test/support/fake-native-api';
import { createTestSession, renderWithSession } from '@/test/support/session-provider';

afterEach(cleanup);

describe('AuditionNotice', () => {
  it('reports the auditioned version and returns to the current one', async () => {
    // Arrange
    const api = createFakeNativeApi();
    const testSession = createTestSession(api);
    renderWithSession(<NoticeBar />, { api, session: testSession });
    api.onAuditionStatusChanged((status) =>
      testSession.store.dispatchHostEvent({ type: 'auditionChanged', status }),
    );

    // Act
    act(() =>
      testSession.store.dispatchHostEvent({
        type: 'auditionChanged',
        status: {
          state: 'live',
          revision: 44,
          range: { startTick: 0, endTick: 3840 },
        },
      }),
    );

    // Assert: the notice names the version that is heard, not the one on the timeline
    expect(screen.getByRole('status', { name: 'Playing version #44' })).toHaveTextContent(
      'The timeline still shows the current version.',
    );

    // Act
    fireEvent.click(screen.getByRole('button', { name: 'Back to current' }));

    // Assert
    await waitFor(() => expect(api.calls).toContain('stopAudition'));
    await waitFor(() =>
      expect(screen.queryByRole('status', { name: 'Playing version #44' })).not.toBeInTheDocument(),
    );
    expect(testSession.store.getState().mirror.audition.state).toBe('idle');
  });
});
