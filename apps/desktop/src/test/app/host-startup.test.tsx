// @vitest-environment jsdom

import '@testing-library/jest-dom/vitest';
import { cleanup, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { createFakeNativeApi } from '@/test/support/fake-native-api';
import { renderDesktopApp } from '@/test/support/desktop-app';

beforeEach(() => {
  vi.stubGlobal(
    'ResizeObserver',
    class {
      observe = vi.fn();
      disconnect = vi.fn();
    },
  );
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe('Host startup', () => {
  it('shows why the Host could not start and reconnects from the window', async () => {
    // Arrange
    const api = createFakeNativeApi({
      hostConnection: { mode: 'disconnected', generation: 0, reason: 'Host is starting' },
    });
    const user = userEvent.setup();
    renderDesktopApp(api);
    expect(await screen.findByText('Starting the Host…')).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Reconnect' })).not.toBeInTheDocument();

    // Act
    api.emitHostConnectionChanged(
      { mode: 'disconnected', generation: 2, reason: 'Riffra Host stopped with exit code: 1' },
      null,
    );

    // Assert
    expect(await screen.findByText('Riffra Host stopped with exit code: 1')).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'Reconnect' }));
    await waitFor(() => expect(screen.getByRole('main')).toBeInTheDocument());
  });
});
