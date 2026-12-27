// @vitest-environment jsdom

import '@testing-library/jest-dom/vitest';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { asDeviceId, asTrackId } from '@/model/ids';
import { canonicalState, defaultSession } from '@/native/preview/fixtures';
import { SessionProvider, SessionRuntime } from '@/session';
import { useSessionContext, type Session } from '@/session/session-context';
import { createFakeNativeApi } from '@/test/support/fake-native-api';
import { stubResizeObserver } from '@/test/support/resize-observer';
import { ScreenSwitch } from '@/web/ScreenSwitch';

function addViewportMeta() {
  const meta = document.createElement('meta');
  meta.name = 'viewport';
  meta.content = 'width=device-width, initial-scale=1.0, viewport-fit=cover';
  document.head.append(meta);
  return meta;
}

function renderBrowser(api = createFakeNativeApi()) {
  return render(
    <SessionProvider api={api}>
      <SessionRuntime>
        <ScreenSwitch />
      </SessionRuntime>
    </SessionProvider>,
  );
}

function sessionWithInstrumentTrack() {
  const session = defaultSession();
  session.arrangement.tracks.push({
    externalAudioSourceTrackIds: [],
    panLaw: 'equalPower',
    id: asTrackId('track:instrument'),
    name: 'Keys',
    kind: 'instrument',
    gainDb: 0,
    pan: 0,
    effects: [],
    instrument: {
      id: asDeviceId('device:keys'),
      name: 'Keys',
      bypassed: false,
      midi: { transposeSemitones: 0, playableNotes: null, keyswitches: [] },
      source: {
        type: 'vst3',
        path: 'C:\\Plugins\\Keys.vst3',
        parameterValues: [],
        disabledPlaceholder: false,
      },
    },
  });
  return session;
}

beforeEach(() => {
  vi.stubGlobal('matchMedia', () => Object.assign(new EventTarget(), { matches: false }));
  stubResizeObserver();
  localStorage.clear();
});

afterEach(() => {
  cleanup();
  localStorage.clear();
  document.querySelector('meta[name="viewport"]')?.remove();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe('ScreenSwitch', () => {
  it('picks the screen from the device, remembers a manual switch, and resizes the viewport', async () => {
    // Arrange
    vi.stubGlobal('screen', { width: 390, height: 844 });
    const meta = addViewportMeta();
    const user = userEvent.setup();
    renderBrowser();

    // Assert: a small device opens the mobile screen without saving a preference.
    await screen.findByRole('button', { name: 'Menu' });
    expect(localStorage.getItem('riffra.screen')).toBeNull();
    expect(meta).toHaveAttribute(
      'content',
      'width=device-width, initial-scale=1.0, viewport-fit=cover',
    );

    // Act
    await user.click(screen.getByRole('button', { name: 'Menu' }));
    await user.click(screen.getByRole('button', { name: 'Desktop view' }));

    // Assert
    await screen.findByRole('button', { name: 'Mobile view' });
    expect(localStorage.getItem('riffra.screen')).toBe('app');
    expect(meta).toHaveAttribute('content', 'width=1100, viewport-fit=cover');

    // Act
    await user.click(screen.getByRole('button', { name: 'Mobile view' }));

    // Assert
    await screen.findByRole('button', { name: 'Menu' });
    expect(localStorage.getItem('riffra.screen')).toBe('mobile');
    expect(meta).toHaveAttribute(
      'content',
      'width=device-width, initial-scale=1.0, viewport-fit=cover',
    );
  });

  it('runs workstation startup on the mobile screen once per session', async () => {
    // Arrange
    vi.stubGlobal('screen', { width: 390, height: 844 });
    addViewportMeta();
    const api = createFakeNativeApi({ atComputer: true });
    const user = userEvent.setup();
    renderBrowser(api);
    await screen.findByRole('button', { name: 'Menu' });
    await waitFor(() => expect(api.calls).toContain('probeAudioDevices'));

    // Act: leave the mobile screen and open it again.
    await user.click(screen.getByRole('button', { name: 'Menu' }));
    await user.click(screen.getByRole('button', { name: 'Desktop view' }));
    await screen.findByRole('button', { name: 'Mobile view' });
    await user.click(screen.getByRole('button', { name: 'Mobile view' }));
    await screen.findByRole('button', { name: 'Menu' });
    await new Promise((resolve) => setTimeout(resolve, 250));

    // Assert
    expect(api.calls.filter((name) => name === 'probeAudioDevices')).toHaveLength(1);
    expect(api.calls.filter((name) => name === 'enableMidiListening')).toHaveLength(1);
    expect(api.calls.filter((name) => name === 'listRecordings')).toHaveLength(1);
  });

  it('keeps computer-only workstation startup off the mobile screen in a browser', async () => {
    // Arrange
    vi.stubGlobal('screen', { width: 390, height: 844 });
    addViewportMeta();
    const api = createFakeNativeApi({ atComputer: false });
    renderBrowser(api);
    await screen.findByRole('button', { name: 'Menu' });

    // Act
    await waitFor(() => expect(api.calls).toContain('listRecordings'));
    await new Promise((resolve) => setTimeout(resolve, 250));

    // Assert
    expect(api.calls).not.toContain('probeAudioDevices');
    expect(api.calls).not.toContain('enableMidiListening');
  });

  it('keeps the session and the selected Track when switching screens', async () => {
    // Arrange
    vi.stubGlobal('screen', { width: 1440, height: 900 });
    addViewportMeta();
    localStorage.setItem('riffra.screen', 'app');
    const sessionState = sessionWithInstrumentTrack();
    const api = createFakeNativeApi({
      bootstrapState: { canonical: canonicalState(sessionState) },
    });
    const captured: Session[] = [];
    function CaptureSession() {
      captured.push(useSessionContext());
      return null;
    }
    const { container } = render(
      <SessionProvider api={api}>
        <SessionRuntime>
          <CaptureSession />
          <ScreenSwitch />
        </SessionRuntime>
      </SessionProvider>,
    );
    await screen.findByRole('button', { name: 'Mobile view' });
    const initialSession = captured[0]!;
    const track = container.querySelector('[data-track-id="track:instrument"] aside')!;
    fireEvent.click(track);
    await waitFor(() =>
      expect(container.querySelector('[data-track-id="track:instrument"]')).toHaveAttribute(
        'data-selected',
        'true',
      ),
    );
    const user = userEvent.setup();

    // Act: open the mobile screen and return to the desktop screen.
    await user.click(screen.getByRole('button', { name: 'Mobile view' }));
    await screen.findByRole('button', { name: 'Menu' });
    expect(captured.every((session) => session === initialSession)).toBe(true);
    expect(initialSession.store.getState().view.workspace.selection).toEqual({
      kind: 'track',
      trackId: asTrackId('track:instrument'),
    });

    await user.click(screen.getByRole('button', { name: 'Menu' }));
    await user.click(screen.getByRole('button', { name: 'Desktop view' }));

    // Assert
    await screen.findByRole('button', { name: 'Mobile view' });
    expect(captured.every((session) => session === initialSession)).toBe(true);
    await waitFor(() =>
      expect(container.querySelector('[data-track-id="track:instrument"]')).toHaveAttribute(
        'data-selected',
        'true',
      ),
    );
  });
});
