import type { ProjectTimebase, TimelineLoopRange, TransportStatus } from '@/model/generated';
import type { NativeApi } from '@/native/native-api';
import { secondsToTicks, ticksToSeconds } from '@/model/timebase';
import { HostConnectionChangedError } from '@/native/invoke';
import { notify } from '@/shared/notify';

export interface TransportSlice {
  status: TransportStatus | null;
  displayTick: number;
  playhead: { current: number };
  reset(): void;
  acceptStatus(status: TransportStatus): void;
  seekLocally(tick: number): void;
  seek(tick: number): Promise<void>;
  /** Playback position in seconds, extrapolated from the last status while playing. */
  currentSeconds(timebase: ProjectTimebase): number;
  advance(now: number, timebase: ProjectTimebase): void;
  play(): Promise<void>;
  pause(): Promise<void>;
  stop(): Promise<void>;
  goToStart(): Promise<void>;
  togglePlayback(): Promise<void>;
}

function meaningfullyChanged(previous: TransportStatus | null, next: TransportStatus): boolean {
  return (
    !previous ||
    previous.state !== next.state ||
    previous.revision !== next.revision ||
    previous.recordingPhase !== next.recordingPhase ||
    previous.recordingStartTick !== next.recordingStartTick ||
    previous.recordingPassOrdinal !== next.recordingPassOrdinal ||
    previous.clockGeneration !== next.clockGeneration ||
    previous.discontinuity !== next.discontinuity ||
    previous.armedTrackIds.join('\u0000') !== next.armedTrackIds.join('\u0000')
  );
}

function reportTransportFailure(error: unknown) {
  if (!(error instanceof HostConnectionChangedError))
    notify.error('Transport command failed', { cause: error });
}

export function createTransportSlice(
  api: Pick<
    NativeApi,
    'playTimeline' | 'pauseTimeline' | 'stopTimeline' | 'goToStartTimeline' | 'seekTimeline'
  >,
  get: () => TransportSlice,
  update: (patch: Partial<TransportSlice>) => void,
  hasSession: () => boolean,
  getLoopRange: () => TimelineLoopRange | null,
): TransportSlice {
  const playhead = { current: 0 };
  let anchor = { tick: 0, at: performance.now(), playing: false };
  let lastUiUpdate = 0;
  let pendingPlay: Promise<void> | null = null;
  const publish = (tick: number) => {
    playhead.current = tick;
    update({ displayTick: tick });
  };
  const immediate = (operation: () => Promise<void>) => {
    pendingPlay = null;
    return Promise.resolve().then(operation).catch(reportTransportFailure);
  };
  return {
    status: null,
    displayTick: 0,
    playhead,
    reset() {
      pendingPlay = null;
      anchor = { tick: 0, at: performance.now(), playing: false };
      lastUiUpdate = 0;
      playhead.current = 0;
      update({ status: null, displayTick: 0 });
    },
    acceptStatus(status) {
      anchor = {
        tick: status.timelineTick,
        at: performance.now(),
        playing: status.state === 'playing',
      };
      playhead.current = status.timelineTick;
      const previous = get();
      const next = meaningfullyChanged(previous.status, status) ? status : previous.status;
      // The Host repeats its status while nothing moves; keep the state identity
      // so only a real change reaches the components that read it.
      if (next === previous.status && previous.displayTick === status.timelineTick) return;
      update({ status: next, displayTick: status.timelineTick });
    },
    seekLocally(tick) {
      anchor = { tick, at: performance.now(), playing: get().status?.state === 'playing' };
      publish(tick);
    },
    async seek(tick) {
      const next = Math.max(0, Math.round(tick));
      get().seekLocally(next);
      try {
        await api.seekTimeline(next);
      } catch (error) {
        if (!(error instanceof HostConnectionChangedError))
          notify.error('Seek failed', { cause: error });
      }
    },
    currentSeconds(timebase) {
      const elapsed = anchor.playing
        ? Math.min(0.5, Math.max(0, (performance.now() - anchor.at) / 1000))
        : 0;
      let seconds = ticksToSeconds(anchor.tick, timebase) + elapsed;
      const loop = getLoopRange();
      if (loop?.enabled) {
        const start = ticksToSeconds(loop.startTick, timebase);
        const end = ticksToSeconds(loop.endTick, timebase);
        const span = end - start;
        if (span > 0 && seconds >= end) seconds = start + ((seconds - end) % span);
      }
      return seconds;
    },
    advance(now, timebase) {
      const tick = secondsToTicks(get().currentSeconds(timebase), timebase);
      playhead.current = tick;
      if (now - lastUiUpdate < 250) return;
      lastUiUpdate = now;
      if (get().displayTick !== tick) update({ displayTick: tick });
    },
    play() {
      if (pendingPlay) return pendingPlay;
      const operation = Promise.resolve()
        .then(async () => {
          if (hasSession()) await api.playTimeline();
        })
        .catch(reportTransportFailure)
        .finally(() => {
          if (pendingPlay === operation) pendingPlay = null;
        });
      pendingPlay = operation;
      return operation;
    },
    pause: () => immediate(() => api.pauseTimeline()),
    stop: () => immediate(() => api.stopTimeline()),
    goToStart: () => immediate(() => api.goToStartTimeline()),
    togglePlayback: () =>
      get().status?.state === 'playing'
        ? get().pause()
        : get().status?.state === 'starting'
          ? get().stop()
          : get().play(),
  };
}
