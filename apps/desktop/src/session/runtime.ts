import { useEffect } from 'react';
import { shallow } from 'zustand/vanilla/shallow';
import { isOutputOverloadActive } from '@/model/audio-status';
import type { AudioStatus } from '@/model/generated';
import { logNativeError } from '@/native/invoke';
import { errorText } from '@/shared/errors';
import { notify } from '@/shared/notify';
import {
  selectActiveProjectId,
  selectCanonical,
  selectHostReady,
  selectStartupRestoreReady,
} from './mirror/selectors';
import type { HostScope } from './mirror/types';
import { recordingsQuery, audioDeviceProbeQuery } from './query/keys';
import { useSessionContext, type Session } from './session-context';

/** Changes of these reach the UI at once; the rest of the audio status is debounced. */
function audioNeedsImmediateUpdate(previous: AudioStatus, next: AudioStatus): boolean {
  return (
    previous.state !== next.state ||
    previous.feedbackSuspected !== next.feedbackSuspected ||
    previous.muteReasons !== next.muteReasons ||
    previous.invalidSamples !== next.invalidSamples ||
    previous.recording.active !== next.recording.active ||
    previous.recording.processing !== next.recording.processing ||
    previous.previewing !== next.previewing ||
    previous.instrumentPreviewing !== next.instrumentPreviewing
  );
}

export function bindSessionRuntime({
  api,
  store,
  meters,
  playbackFrames,
  queries,
  actions,
}: Session): () => void {
  let disposed = false;
  let hostUnlisten: (() => void) | null = null;
  let startupUnlisten: (() => void) | null = null;
  let projectionRequest = 0;
  let projectionEvent = 0;
  let transportRequest = 0;
  let frame = 0;
  let initialLoadTimer: ReturnType<typeof setTimeout> | null = null;
  let initiallyLoaded: HostScope | null = null;
  let rigLoaded: HostScope | null = null;
  let audioTimer: ReturnType<typeof setTimeout> | null = null;
  let pendingAudio: AudioStatus | null = null;
  const mirror = () => store.getState().mirror;

  const applyAudioStatus = (status: AudioStatus) => {
    if (status.feedbackSuspected && !mirror().audioStatus.feedbackSuspected)
      notify.error('Feedback detected', {
        message: 'Output was muted to protect your hearing and speakers.',
      });
    if (isOutputOverloadActive(status) && !isOutputOverloadActive(mirror().audioStatus))
      notify.error('Output overload', { message: status.message });
    store.dispatchHostEvent({ type: 'audioStatusChanged', status });
  };
  const clearPendingAudio = () => {
    if (audioTimer !== null) clearTimeout(audioTimer);
    audioTimer = null;
    pendingAudio = null;
  };
  const flushAudio = () => {
    const next = pendingAudio;
    clearPendingAudio();
    if (next) applyAudioStatus(next);
  };
  const cancelInitialLoad = () => {
    if (initialLoadTimer !== null) clearTimeout(initialLoadTimer);
    initialLoadTimer = null;
  };
  const loadTransportPosition = () => {
    const request = ++transportRequest;
    const version = actions.transport.positionVersion();
    void api
      .getAudioStatus()
      .then((status) => {
        if (
          !disposed &&
          request === transportRequest &&
          version === actions.transport.positionVersion() &&
          status.timelineTick != null
        )
          actions.transport.seekLocally(status.timelineTick);
      })
      .catch(logNativeError('getAudioStatus'));
  };
  const loadProjection = () => {
    const request = ++projectionRequest;
    const seenEvent = projectionEvent;
    void api
      .getRuntimeProjectionStatus()
      .then((status) => {
        if (!disposed && request === projectionRequest && seenEvent === projectionEvent)
          store.dispatchHostEvent({ type: 'runtimeProjectionChanged', status });
      })
      .catch(logNativeError('getRuntimeProjectionStatus'));
  };
  /** Loads what a connected Host is asked once, after its first Project is shown. */
  const scheduleInitialLoad = () => {
    const { hostScope, projectScope } = mirror();
    if (initiallyLoaded === hostScope || mirror().bootstrap.kind !== 'ready') return;
    const { generation } = projectScope;
    initialLoadTimer = setTimeout(() => {
      initialLoadTimer = null;
      if (mirror().projectScope.generation !== generation || !selectHostReady(mirror())) return;
      initiallyLoaded = hostScope;
      queries.ensure(mirror(), recordingsQuery(api));
      queries.ensure(mirror(), audioDeviceProbeQuery(api));
      void actions.audio.enableMidi().catch(logNativeError('enableMidi'));
      const before = mirror().audioStatus;
      void api
        .getAudioStatus()
        .then((status) => {
          if (
            !disposed &&
            !pendingAudio &&
            mirror().hostScope === hostScope &&
            mirror().audioStatus === before
          )
            applyAudioStatus(status);
        })
        .catch(logNativeError('getAudioStatus'));
    }, 150);
  };

  const clockRunning = () =>
    !disposed && selectHostReady(mirror()) && mirror().transportStatus?.state === 'playing';
  const animate = (now: number) => {
    frame = 0;
    const current = mirror();
    if (!clockRunning() || current.bootstrap.kind !== 'ready') return;
    actions.transport.advance(now, current.bootstrap.boot.canonical.session.arrangement.timebase);
    playbackFrames.run();
    if (clockRunning() && frame === 0) frame = requestAnimationFrame(animate);
  };

  let observedScope = false;
  const subscriptions = [
    store.subscribe(
      ({ mirror: state }) =>
        [
          state.hostScope.hostGeneration,
          state.projectScope.projectId,
          state.projectScope.sessionId,
          selectHostReady(state),
        ] as const,
      ([hostGeneration, projectId, sessionId, ready], previous) => {
        const changed =
          !observedScope ||
          hostGeneration !== previous[0] ||
          projectId !== previous[1] ||
          sessionId !== previous[2];
        observedScope = true;
        cancelInitialLoad();
        projectionRequest += 1;
        transportRequest += 1;
        if (changed) {
          meters.reset();
          actions.transport.reset();
        }
        if (!ready) {
          meters.markUnavailable();
          clearPendingAudio();
          rigLoaded = null;
          initiallyLoaded = null;
          return;
        }
        if (projectId !== null) {
          loadTransportPosition();
          loadProjection();
        }
        const { hostScope, bootstrap } = mirror();
        if (bootstrap.kind === 'idle') void actions.project.bootstrap();
        if (rigLoaded !== hostScope) {
          rigLoaded = hostScope;
          void actions.rig.load();
        }
        scheduleInitialLoad();
      },
      { equalityFn: shallow, fireImmediately: true },
    ),
    store.subscribe(
      ({ mirror: state }) =>
        [
          selectHostReady(state),
          state.transportStatus?.state === 'playing',
          selectCanonical(state)?.session.arrangement.timebase,
        ] as const,
      () => {
        if (clockRunning()) {
          if (frame === 0) frame = requestAnimationFrame(animate);
        } else {
          cancelAnimationFrame(frame);
          frame = 0;
        }
      },
      { equalityFn: shallow, fireImmediately: true },
    ),
    store.subscribe(
      ({ mirror: state }) => selectStartupRestoreReady(state),
      (ready) => {
        if (ready) void actions.runtime.tryStartupRestore();
      },
      { fireImmediately: true },
    ),
  ];
  const stops = [
    api.onRuntimeRestarted(() => notify.info('Audio engine restarted')),
    api.onRecordingFinalized((event) => {
      queries.invalidate(mirror(), recordingsQuery(api));
      if (!event.succeeded && event.message)
        notify.error('Recording could not be finalized', {
          message: 'The recorded files were kept in the Inbox.',
          cause: event.message,
        });
    }),
    api.onTransportStatus(actions.transport.acceptStatus),
    api.onCanonicalStateChanged((canonical) =>
      store.dispatchHostEvent({ type: 'canonicalChanged', canonical }),
    ),
    api.onAuditionStatusChanged((status) =>
      store.dispatchHostEvent({ type: 'auditionChanged', status }),
    ),
    api.onProjectStateChanged((projectState) =>
      store.dispatchHostEvent({ type: 'projectListChanged', projectState }),
    ),
    api.onProjectActivated((activation) =>
      store.dispatchHostEvent({ type: 'projectActivated', activation }),
    ),
    api.onScoreSyncStatusChanged((status) =>
      store.dispatchHostEvent({ type: 'scoreSyncChanged', status }),
    ),
    api.onRigStateChanged((state) => store.dispatchHostEvent({ type: 'rigStateChanged', state })),
    api.onJobStatusChanged((status) =>
      store.dispatchHostEvent({ type: 'jobStatusChanged', status }),
    ),
    api.onRuntimeProjectionStatus((status) => {
      projectionEvent += 1;
      store.dispatchHostEvent({ type: 'runtimeProjectionChanged', status });
    }),
    api.onAudioStatus((status) => {
      if (status.state === 'faulted' || status.state === 'offline' || status.state === 'starting')
        meters.markUnavailable();
      meters.publishSummary({
        inputPeak: status.inputPeak,
        outputPeak: status.outputPeak,
        invalidSamples: status.invalidSamples,
        feedbackSuspected: status.feedbackSuspected,
      });
      pendingAudio = status;
      if (audioNeedsImmediateUpdate(mirror().audioStatus, status)) flushAudio();
      else audioTimer ??= setTimeout(flushAudio, 100);
    }),
    api.onAudioMeters((frame) => meters.publish(frame, selectActiveProjectId(mirror()))),
  ];
  void api
    .onHostConnectionChanged((event) => {
      if (!disposed) actions.host.acceptEvent(event);
    })
    .then((stop) => {
      if (disposed) stop();
      else hostUnlisten = stop;
    })
    .catch((error: unknown) => {
      if (!disposed) actions.host.reportError(errorText(error));
    })
    .finally(() => {
      // Reading the state only once changes are observed leaves no gap in
      // which the connection could settle unnoticed.
      if (!disposed) void actions.host.refresh();
    });
  void api
    .onRuntimeStartupFinished(({ succeeded }) => {
      if (!disposed) store.dispatchHostEvent({ type: 'runtimeStartupFinished', succeeded });
    })
    .then((stop) => {
      if (disposed) stop();
      else startupUnlisten = stop;
    })
    .catch(logNativeError('onRuntimeStartupFinished'));
  return () => {
    disposed = true;
    subscriptions.forEach((stop) => stop());
    cancelAnimationFrame(frame);
    cancelInitialLoad();
    clearPendingAudio();
    stops.forEach((stop) => stop());
    hostUnlisten?.();
    startupUnlisten?.();
  };
}

/** Binds the Native events and timers of the session for the app's lifetime. */
export function useSessionRuntime() {
  const session = useSessionContext();
  useEffect(() => bindSessionRuntime(session), [session]);
}
