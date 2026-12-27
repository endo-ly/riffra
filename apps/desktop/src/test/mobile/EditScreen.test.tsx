// @vitest-environment jsdom
import '@testing-library/jest-dom/vitest';
import { act, cleanup, fireEvent, screen } from '@testing-library/react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { EditScreen } from '@/mobile/edit/EditScreen';
import { asTrackId } from '@/model/ids';
import { canonicalState, defaultSession } from '@/native/preview/fixtures';
import { createFakeNativeApi } from '@/test/support/fake-native-api';
import { stubResizeObserver } from '@/test/support/resize-observer';
import { createTestSession, renderWithSession } from '@/test/support/session-provider';

beforeEach(() => {
  stubResizeObserver();
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

it('follows a finger once the first track is added to an empty song', async () => {
  // Arrange
  const empty = defaultSession();
  empty.arrangement.tracks = [];
  const api = createFakeNativeApi({ bootstrapState: { canonical: canonicalState(empty) } });
  const session = createTestSession(api);
  renderWithSession(<EditScreen onOpenTrack={vi.fn()} />, { api, session });
  await screen.findByText('No tracks yet');
  const filled = structuredClone(empty);
  filled.arrangement.tracks.push({
    externalAudioSourceTrackIds: [],
    panLaw: 'equalPower',
    id: asTrackId('track:first'),
    name: 'Keys',
    kind: 'audio',
    gainDb: 0,
    pan: 0,
    effects: [],
  });
  const canonical = canonicalState(filled);
  act(() =>
    session.store.dispatchHostEvent({
      type: 'canonicalChanged',
      canonical: { ...canonical, sequence: canonical.sequence + 1 },
    }),
  );
  const name = await screen.findByRole('button', { name: 'Keys' });
  const captured = vi.fn();
  for (let element: Element | null = name; element; element = element.parentElement) {
    element.hasPointerCapture = () => false;
    element.setPointerCapture = captured;
  }

  // Act
  fireEvent.pointerDown(name, { pointerId: 1, pointerType: 'touch', clientX: 200, clientY: 200 });
  fireEvent.pointerMove(name, { pointerId: 1, pointerType: 'touch', clientX: 120, clientY: 200 });

  // Assert
  expect(captured).toHaveBeenCalledWith(1);
});
