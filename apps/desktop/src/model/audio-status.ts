import type { AudioStatus } from './generated';

/**
 * Audio safety state transitions. The Runtime remains the source of truth for
 * engine health and every mute owner.
 */

/** Native safety bit owned by the user's emergency mute. */
const USER_EMERGENCY_MUTE = 1 << 0;
/** Native safety bit owned by startup and audio-device transitions. */
const ENGINE_TRANSITION_MUTE = 1 << 1;
/** Native safety bit engaged when the output exceeded the overload level or was not finite. */
const OUTPUT_OVERLOAD_MUTE = 1 << 4;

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

/** Returns whether the output overload protection currently mutes the output. */
export function isOutputOverloadActive(audio: Pick<AudioStatus, 'muteReasons'>): boolean {
  return (audio.muteReasons & OUTPUT_OVERLOAD_MUTE) !== 0;
}

/**
 * Whether two audio statuses describe the same engine state. Playback position
 * travels through the transport, so the timeline tick is not part of it.
 */
export function audioStatusEqual(a: AudioStatus, b: AudioStatus): boolean {
  return (
    a.state === b.state &&
    a.muteReasons === b.muteReasons &&
    a.deviceSilenced === b.deviceSilenced &&
    a.driver === b.driver &&
    a.inputDevice === b.inputDevice &&
    a.inputChannel === b.inputChannel &&
    a.outputDevice === b.outputDevice &&
    a.sampleRate === b.sampleRate &&
    a.bufferSize === b.bufferSize &&
    a.roundTripMs === b.roundTripMs &&
    a.midiInputActive === b.midiInputActive &&
    a.midiMessages === b.midiMessages &&
    a.lastMidiNote === b.lastMidiNote &&
    a.previewing === b.previewing &&
    a.instrumentPreviewing === b.instrumentPreviewing &&
    a.message === b.message &&
    sameFields(a.recording, b.recording) &&
    sameFieldsAll(a.inputChannels, b.inputChannels) &&
    sameFieldsAll(a.outputChannels, b.outputChannels) &&
    sameFieldsAll(a.midiInputs, b.midiInputs) &&
    sameFieldsAll(a.midiOutputs, b.midiOutputs)
  );
}

function sameFields(a: object, b: object): boolean {
  const left = a as Record<string, unknown>;
  const right = b as Record<string, unknown>;
  const keys = Object.keys(left);
  return keys.length === Object.keys(right).length && keys.every((key) => left[key] === right[key]);
}

function sameFieldsAll(a: readonly object[], b: readonly object[]): boolean {
  return (
    a.length === b.length &&
    a.every((item, index) => {
      const other = b[index];
      return other !== undefined && sameFields(item, other);
    })
  );
}
