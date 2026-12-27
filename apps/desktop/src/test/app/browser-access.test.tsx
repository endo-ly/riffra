// @vitest-environment jsdom

import '@testing-library/jest-dom/vitest';
import { cleanup, fireEvent, screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { asDeviceId, asTrackId } from '@/model/ids';
import { canonicalState, defaultSession } from '@/native/preview/fixtures';
import { createFakeNativeApi } from '@/test/support/fake-native-api';
import { renderDesktopApp } from '@/test/support/desktop-app';

const COMPUTER_ONLY_CALLS = [
  'probeAudioDevices',
  'enableMidiListening',
  'checkForAppUpdate',
  'setLiveMidiTarget',
  'startScanJob',
  'retryStartupRuntime',
] as const;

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

function expectNoComputerOnlyCalls(calls: readonly string[]) {
  for (const name of COMPUTER_ONLY_CALLS) expect(calls).not.toContain(name);
}

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

describe('app opened from a browser', () => {
  it('sends no computer-only command on startup or when a Track is selected', async () => {
    // Arrange
    const session = sessionWithInstrumentTrack();
    const api = createFakeNativeApi({
      atComputer: false,
      bootstrapState: { canonical: canonicalState(session) },
    });
    const { container } = renderDesktopApp(api);
    await waitFor(() => expect(screen.getByRole('main')).toBeInTheDocument());
    await waitFor(() => expect(api.calls).toContain('onAudioStatus'));
    await new Promise((resolve) => setTimeout(resolve, 200));

    // Assert: startup leaves out device probing, MIDI listening, updates, and restore scans.
    expectNoComputerOnlyCalls(api.calls);

    // Act: select the Track in the arrange view.
    const track = container.querySelector('[data-track-id="track:instrument"] aside')!;
    fireEvent.click(track);
    await waitFor(() =>
      expect(container.querySelector('[data-track-id="track:instrument"]')).toHaveAttribute(
        'data-selected',
        'true',
      ),
    );

    // Assert: selecting a Track does not arm live MIDI input on the computer.
    expectNoComputerOnlyCalls(api.calls);
  });
});
