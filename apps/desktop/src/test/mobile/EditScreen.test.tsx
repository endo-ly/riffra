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
  const { container } = renderWithSession(<EditScreen onOpenTrack={vi.fn()} />, { api, session });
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
  const scroller = container.firstElementChild as HTMLDivElement;
  Object.defineProperty(scroller, 'clientWidth', { configurable: true, value: 390 });
  Object.defineProperty(scroller, 'clientHeight', { configurable: true, value: 600 });
  Object.defineProperty(scroller, 'scrollWidth', { configurable: true, value: 1_000 });
  Object.defineProperty(scroller, 'scrollHeight', { configurable: true, value: 600 });
  for (let element: Element | null = name; element; element = element.parentElement) {
    element.hasPointerCapture = () => false;
    element.setPointerCapture = vi.fn();
  }

  // Act: drag the timeline to the left.
  fireEvent.pointerDown(name, { pointerId: 1, pointerType: 'touch', clientX: 200, clientY: 200 });
  fireEvent.pointerMove(name, { pointerId: 1, pointerType: 'touch', clientX: 120, clientY: 200 });

  // Assert
  expect(scroller.scrollLeft).toBe(80);
});
