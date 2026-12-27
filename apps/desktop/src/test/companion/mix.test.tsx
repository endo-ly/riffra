// @vitest-environment jsdom

import '@testing-library/jest-dom/vitest';
import { act, cleanup, fireEvent, screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';
import { MixScreen } from '@/companion/MixScreen';
import { asTrackId } from '@/model/ids';
import { canonicalState, defaultSession } from '@/native/preview/fixtures';
import { createFakeNativeApi } from '@/test/support/fake-native-api';
import { renderWithSession } from '@/test/support/session-provider';

function sessionWithTrack() {
  const session = defaultSession();
  session.arrangement.tracks = [
    {
      id: asTrackId('track:1'),
      name: 'Bass',
      kind: 'audio',
      gainDb: 0,
      pan: 0,
      panLaw: 'equalPower',
      externalAudioSourceTrackIds: [],
      effects: [],
    },
  ];
  return session;
}

afterEach(cleanup);

describe('Companion mix controls', () => {
  it('sends no command while dragging a channel or master volume', async () => {
    // Arrange
    const session = sessionWithTrack();
    const api = createFakeNativeApi({
      bootstrapState: { canonical: canonicalState(session) },
    });
    renderWithSession(<MixScreen disabled={false} />, { api, seed: { session } });
    const channel = screen.getByRole('slider', { name: 'Bass volume' });
    const master = screen.getByRole('slider', { name: 'Master volume' });

    // Act: drag both sliders without releasing them.
    await act(async () => {
      fireEvent.pointerDown(channel);
      fireEvent.change(channel, { target: { value: '-6' } });
      fireEvent.pointerDown(master);
      fireEvent.change(master, { target: { value: '-4' } });
      await new Promise((resolve) => setTimeout(resolve, 60));
    });

    // Assert
    expect(api.calls).not.toContain('previewChannelMix');
    expect(api.calls).not.toContain('previewMasterGainDb');
    expect(api.calls).not.toContain('updateTrack');
    expect(api.calls).not.toContain('setMasterGainDb');

    // Act: releasing commits once.
    await act(async () => {
      fireEvent.pointerUp(channel);
      fireEvent.pointerUp(master);
      await Promise.resolve();
    });

    // Assert
    await waitFor(() => expect(api.calls).toContain('updateTrack'));
    await waitFor(() => expect(api.calls).toContain('setMasterGainDb'));
    expect(api.calls).not.toContain('previewChannelMix');
    expect(api.calls).not.toContain('previewMasterGainDb');
  });
});
