import type { AudioClip, CreativeSession, MidiClip, ProjectTimebase } from './generated';
import { secondsToTicks, ticksToSeconds } from './timebase';

export function clipDurationTicks(clip: AudioClip, timebase: ProjectTimebase) {
  return Math.max(
    1,
    secondsToTicks(
      ticksToSeconds(clip.startTick, timebase) +
        clip.timelineDuration.frames / clip.timelineDuration.sampleRate,
      timebase,
    ) - clip.startTick,
  );
}

export function midiClipDurationTicks(clip: MidiClip) {
  return Math.max(1, Math.round(clip.durationTicks));
}

export function timelineObjectEndTick(clip: AudioClip | MidiClip, timebase: ProjectTimebase) {
  return (
    clip.startTick +
    ('durationTicks' in clip ? midiClipDurationTicks(clip) : clipDurationTicks(clip, timebase))
  );
}

export function sessionEndTick(session: CreativeSession): number {
  const { arrangement, settings } = session;
  let end = settings.mixdown.musicalEndTick;
  for (const clip of arrangement.audioClips) {
    end = Math.max(end, timelineObjectEndTick(clip, arrangement.timebase));
  }
  for (const clip of arrangement.midiClips) {
    end = Math.max(end, clip.startTick + clip.durationTicks);
  }
  return end;
}
