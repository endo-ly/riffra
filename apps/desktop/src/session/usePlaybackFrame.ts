import { useEffect } from 'react';
import { useStableCallback } from '@/shared/hooks/useStableCallback';
import type { PlaybackFrameCallback } from './playback-frames';
import { useSessionContext } from './session-context';

/**
 * Calls the latest `callback` on every frame the playback clock runs, after the
 * playhead has advanced, for as long as the component is mounted.
 */
export function usePlaybackFrame(callback: PlaybackFrameCallback): void {
  const { playbackFrames } = useSessionContext();
  const onFrame = useStableCallback(callback);
  useEffect(() => playbackFrames.subscribe(onFrame), [onFrame, playbackFrames]);
}
