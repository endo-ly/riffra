// @vitest-environment jsdom
import '@testing-library/jest-dom/vitest';
import { act, cleanup, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { HistorySheet } from '@/mobile/sheets/HistorySheet';
import type { HistoryDiff, RevisionMeta } from '@/model/generated';
import { canonicalState, defaultHistory, defaultSession } from '@/native/preview/fixtures';
import { createFakeNativeApi } from '@/test/support/fake-native-api';
import { createTestSession, renderWithSession } from '@/test/support/session-provider';

const originalScrollIntoView = Element.prototype.scrollIntoView;

const revision = (number: number): RevisionMeta => ({
  number,
  createdAtMs: 1_700_000_000_000 + number * 60_000,
  origin: 'person',
  action: 'edit',
});

beforeEach(() => {
  vi.stubGlobal(
    'IntersectionObserver',
    class {
      observe = vi.fn();
      unobserve = vi.fn();
      disconnect = vi.fn();
    },
  );
  Element.prototype.scrollIntoView = vi.fn();
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  if (originalScrollIntoView) {
    Element.prototype.scrollIntoView = originalScrollIntoView;
  } else {
    Reflect.deleteProperty(Element.prototype, 'scrollIntoView');
  }
});

it('loops the change once, then only swaps the version that is heard', async () => {
  // Arrange
  const range = { startTick: 3840, endTick: 7680 };
  const diff: HistoryDiff = {
    from: revision(1),
    to: revision(2),
    ppq: 960,
    changes: [],
    groups: [
      { trackId: null, range, changes: [], notesAdded: 1, notesRemoved: 0, notesModified: 0 },
    ],
  };
  const calls: string[] = [];
  const history = defaultHistory({ head: revision(2) });
  const api = createFakeNativeApi({
    bootstrapState: { canonical: canonicalState(defaultSession(), undefined, history) },
  });
  api.setResponse('listHistory', {
    entries: [revision(1), revision(2)],
    head: 2,
    scoreBase: null,
  });
  api.setResponse('diffHistory', diff);
  api.setResponse('playTimeline', () => {
    calls.push('play');
  });
  api.setResponse('startAudition', (params: { revision: number }) => {
    calls.push(`audition ${params.revision}`);
  });
  api.setResponse('stopAudition', () => {
    calls.push('current');
  });
  const session = createTestSession(api);
  renderWithSession(<HistorySheet />, { api, session });
  const user = userEvent.setup();
  await user.click(await screen.findByRole('button', { name: /^#2/ }));

  // Act
  await user.click(await screen.findByRole('button', { name: 'Before' }));
  act(() =>
    session.store.dispatchHostEvent({
      type: 'auditionChanged',
      status: { state: 'preparing', revision: 1 },
    }),
  );

  // Assert
  expect(calls).toEqual(['play', 'audition 1']);
  expect(screen.getByRole('button', { name: 'Preparing…' })).toHaveAttribute(
    'aria-pressed',
    'true',
  );

  // Act
  await user.click(screen.getByRole('button', { name: 'After' }));

  // Assert
  expect(calls).toEqual(['play', 'audition 1', 'current']);
});
