import { describe, expect, it } from 'vitest';
import { isEmergencyMuteActive, isEngineTransitionMuteActive } from '@/model/audio-status';
import { fakeAudioStatus } from '@/test/support/fake-native-api';

describe('audio mute ownership', () => {
  it('distinguishes user emergency mute from engine transition mute', () => {
    const userEmergency = fakeAudioStatus({ state: 'muted', muteReasons: 1 });
    const engineTransition = fakeAudioStatus({ state: 'muted', muteReasons: 2 });
    const unmuted = fakeAudioStatus({ state: 'ready', muteReasons: 0 });

    expect(isEmergencyMuteActive(userEmergency)).toBe(true);
    expect(isEmergencyMuteActive(engineTransition)).toBe(false);
    expect(isEmergencyMuteActive(unmuted)).toBe(false);
    expect(isEngineTransitionMuteActive(engineTransition)).toBe(true);
    expect(isEngineTransitionMuteActive(userEmergency)).toBe(false);
  });
});
