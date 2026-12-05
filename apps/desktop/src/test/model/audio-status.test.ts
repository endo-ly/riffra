import { describe, expect, it } from 'vitest';
import { isEmergencyMuteActive, isEngineTransitionMuteActive } from '@/model/audio-status';
import { fakeAudioStatus } from '@/test/support/fake-native-api';

describe('audio mute ownership', () => {
  it('treats only the user emergency bit as an active emergency mute', () => {
    // Arrange
    const userEmergency = fakeAudioStatus({ state: 'muted', muteReasons: 1 });
    const engineTransition = fakeAudioStatus({ state: 'muted', muteReasons: 2 });
    const unmuted = fakeAudioStatus({ state: 'ready', muteReasons: 0 });

    // Act / Assert
    expect(isEmergencyMuteActive(userEmergency)).toBe(true);
    expect(isEmergencyMuteActive(engineTransition)).toBe(false);
    expect(isEmergencyMuteActive(unmuted)).toBe(false);
  });

  it('reports an engine transition independently from the emergency mute', () => {
    // Arrange
    const engineTransition = fakeAudioStatus({ state: 'muted', muteReasons: 2 });
    const userEmergency = fakeAudioStatus({ state: 'muted', muteReasons: 1 });

    // Act / Assert
    expect(isEngineTransitionMuteActive(engineTransition)).toBe(true);
    expect(isEngineTransitionMuteActive(userEmergency)).toBe(false);
  });
});
