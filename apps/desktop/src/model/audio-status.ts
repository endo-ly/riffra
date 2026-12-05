import type { AudioStatus } from './generated';

/**
 * Audio safety state transitions. The Runtime remains the source of truth for
 * engine health and every mute owner.
 */

/** Native safety bit owned by the user's emergency mute. */
const USER_EMERGENCY_MUTE = 1 << 0;
/** Native safety bit owned by startup and audio-device transitions. */
const ENGINE_TRANSITION_MUTE = 1 << 1;

/**
 * Returns true when the audio engine can continue running commands.
 */
export function isAudioEngineUsable(audio: Pick<AudioStatus, 'state'>): boolean {
  return audio.state !== 'faulted' && audio.state !== 'offline';
}

/** Returns whether the user's emergency mute currently owns the output. */
export function isEmergencyMuteActive(audio: Pick<AudioStatus, 'muteReasons'>): boolean {
  return (audio.muteReasons & USER_EMERGENCY_MUTE) !== 0;
}

/** Returns whether a startup or audio-device transition still mutes the output. */
export function isEngineTransitionMuteActive(audio: Pick<AudioStatus, 'muteReasons'>): boolean {
  return (audio.muteReasons & ENGINE_TRANSITION_MUTE) !== 0;
}
