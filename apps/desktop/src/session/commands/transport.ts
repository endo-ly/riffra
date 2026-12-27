import { isAudioEngineUsable } from '@/model/audio-status';
import type { ProjectTimebase, TransportStatus } from '@/model/generated';
import { secondsToTicks, ticksToSeconds } from '@/model/timebase';
import { HostConnectionChangedError } from '@/native/invoke';
import type { NativeApi } from '@/native/native-api';
import { notify } from '@/shared/notify';
import { selectSession, selectWork } from '../mirror/selectors';
import type { SessionStore } from '../store';
import { decidePlayback, hostOutputKind, type ListeningActions } from './listening';

function reportTransportFailure(error: unknown) {
  if (!(error instanceof HostConnectionChangedError))
    notify.error('Transport command failed', { cause: error });
}

/** Transport commands and the playhead extrapolated between Host statuses. */
export function createTransportActions(
  api: Pick<
    NativeApi,
    | 'output'
    | 'playTimeline'
    | 'pauseTimeline'
    | 'stopTimeline'
    | 'goToStartTimeline'
    | 'seekTimeline'
  >,
  store: SessionStore,
  listening: ListeningActions,
) {
  const playhead = { current: 0 };
  let anchor = { tick: 0, at: performance.now(), playing: false };
  let lastUiUpdate = 0;
  let version = 0;
  let pendingPlay: Promise<void> | null = null;
  const mirror = () => store.getState().mirror;
  const display = (tick: number) =>
    store.dispatchHostEvent({ type: 'transportTickDisplayed', tick });
  const immediate = (operation: () => Promise<void>) => {
    pendingPlay = null;
    return Promise.resolve().then(operation).catch(reportTransportFailure);
  };
  const seekLocally = (tick: number) => {
    version += 1;
    anchor = {
      tick,
      at: performance.now(),
      playing: mirror().transportStatus?.state === 'playing',
    };
    playhead.current = tick;
    display(tick);
  };
  /** Playback position in seconds, extrapolated from the last status while playing. */
  const currentSeconds = (timebase: ProjectTimebase) => {
    const elapsed = anchor.playing
      ? Math.min(0.5, Math.max(0, (performance.now() - anchor.at) / 1000))
      : 0;
    let seconds = ticksToSeconds(anchor.tick, timebase) + elapsed;
    const loop = selectWork(mirror())?.loopRange;
    if (loop?.enabled) {
      const start = ticksToSeconds(loop.startTick, timebase);
      const end = ticksToSeconds(loop.endTick, timebase);
      const span = end - start;
      if (span > 0 && seconds >= end) seconds = start + ((seconds - end) % span);
    }
    return seconds;
  };
  const play = () => {
    if (pendingPlay) return pendingPlay;
    const operation = listening
      .withListening(async () => {
        if (selectSession(mirror())) await api.playTimeline();
      })
      .then(() => undefined, reportTransportFailure)
      .finally(() => {
        if (pendingPlay === operation) pendingPlay = null;
      });
    pendingPlay = operation;
    return operation;
  };
  const pause = () => immediate(() => api.pauseTimeline());
  const stop = () => immediate(() => api.stopTimeline());

  return {
    playhead,
    /** Changes with every applied position, so a slower read cannot override it. */
    positionVersion: () => version,
    reset() {
      version += 1;
      pendingPlay = null;
      anchor = { tick: 0, at: performance.now(), playing: false };
      lastUiUpdate = 0;
      playhead.current = 0;
      store.dispatchHostEvent({ type: 'transportStatusChanged', status: null });
    },
    acceptStatus(status: TransportStatus) {
      version += 1;
      anchor = {
        tick: status.timelineTick,
        at: performance.now(),
        playing: status.state === 'playing',
      };
      playhead.current = status.timelineTick;
      store.dispatchHostEvent({ type: 'transportStatusChanged', status });
    },
    seekLocally,
    async seek(tick: number) {
      const next = Math.max(0, Math.round(tick));
      seekLocally(next);
      try {
        await api.seekTimeline(next);
      } catch (error) {
        if (!(error instanceof HostConnectionChangedError))
          notify.error('Seek failed', { cause: error });
      }
    },
    currentSeconds,
    advance(now: number, timebase: ProjectTimebase) {
      const tick = secondsToTicks(currentSeconds(timebase), timebase);
      playhead.current = tick;
      if (now - lastUiUpdate < 250) return;
      lastUiUpdate = now;
      display(tick);
    },
    play,
    pause,
    stop,
    goToStart: () => immediate(() => api.goToStartTimeline()),
    togglePlayback() {
      const current = mirror();
      const decision = decidePlayback(
        current.transportStatus?.state,
        hostOutputKind(api),
        isAudioEngineUsable(current.audioStatus),
      );
      if (decision.disabled) return Promise.resolve();
      switch (decision.action) {
        case 'play':
          return play();
        case 'pause':
          return pause();
        case 'connect':
          return listening.connect().catch((error: unknown) => {
            if (!(error instanceof HostConnectionChangedError))
              notify.error('Playback could not start', { cause: error });
          });
        case 'stopTransport':
          return stop();
        case 'stopOutput':
          listening.stop();
          return Promise.resolve();
      }
    },
  };
}
