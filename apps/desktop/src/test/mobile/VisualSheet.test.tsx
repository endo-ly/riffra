// @vitest-environment jsdom
import '@testing-library/jest-dom/vitest';
import { cleanup, fireEvent, screen, within } from '@testing-library/react';
import { afterEach, expect, it } from 'vitest';
import { VisualSheet } from '@/mobile/sheets/VisualSheet';
import { createFakeNativeApi } from '@/test/support/fake-native-api';
import { createTestSession, renderWithSession } from '@/test/support/session-provider';

afterEach(cleanup);

it('allows changing the color mode while the Showcase frame is fixed', () => {
  // Arrange
  const api = createFakeNativeApi();
  const session = createTestSession(api);
  session.actions.workspace.setShowcaseFrame('16:9');
  renderWithSession(<VisualSheet />, { api, session });
  const colorBy = within(screen.getByRole('group', { name: 'Color by' }));
  const harmony = colorBy.getByRole('button', { name: 'Harmony' });
  expect(harmony).toBeEnabled();

  // Act
  fireEvent.click(harmony);

  // Assert
  expect(harmony).toHaveAttribute('aria-pressed', 'true');
  expect(session.store.getState().view.workspace.showcaseColorMode).toBe('harmony');
});
