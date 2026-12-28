import { audioStatusEqual } from '@/model/audio-status';
import { isTerminalJobState } from '@/model/job-state';
import type {
  BootstrapState,
  ClientCanonicalState,
  RuntimeProjectionStatus,
  TransportStatus,
} from '@/model/generated';
import { reconcileCanonical } from '@/model/reconcile-canonical';
import { buildSessionReadModel } from '@/model/session-read-model';
import { hostSessionState } from './initial';
import { selectBoot } from './selectors';
import type { HostMirrorEvent, HostMirrorState } from './types';

const genericProjectionFailure = 'Audio preparation failed. Retry to prepare audio.';
const preservedProjectionFailure =
  'Audio preparation failed. The previous playback state remains available.';

export type CanonicalAcceptance = 'applied' | 'already-current' | 'rejected';

/** How the mirror treats a canonical state: only newer states of the active Project apply. */
export function canonicalAcceptance(
  state: HostMirrorState,
  canonical: ClientCanonicalState,
): CanonicalAcceptance {
  const boot = selectBoot(state);
  if (
    !boot ||
    canonical.projectId !== boot.projectState.activeProjectId ||
    canonical.projectId !== boot.canonical.projectId ||
    canonical.sequence < boot.canonical.sequence
  )
    return 'rejected';
  return canonical.sequence === boot.canonical.sequence ? 'already-current' : 'applied';
}

function withBoot(state: HostMirrorState, boot: BootstrapState): HostMirrorState {
  return {
    ...state,
    bootstrap: { kind: 'ready', boot },
    readModel: buildSessionReadModel(state.readModel, boot.canonical.session),
  };
}

function applyBootstrap(state: HostMirrorState, next: BootstrapState): HostMirrorState {
  const current = selectBoot(state)?.canonical;
  const canonical =
    current &&
    current.projectId === next.canonical.projectId &&
    current.sequence > next.canonical.sequence
      ? current
      : reconcileCanonical(current, next.canonical);
  return {
    ...withBoot(state, { ...next, canonical }),
    lastActivation: {
      projectId: next.projectState.activeProjectId,
      sequence: next.canonical.sequence,
    },
    scoreSync: next.scoreSync ?? null,
    // The startup event is newer than any bootstrap snapshot.
    ...(state.runtimeStartupFinished
      ? {}
      : {
          runtimeStarted: next.runtimeStarted,
          runtimeStartupFinished: next.runtimeStartupFinished,
        }),
  };
}

function projectionFailureMessage(status: RuntimeProjectionStatus): string {
  if (status.lastError) return `Audio preparation failed: ${status.lastError}`;
  return status.activeProjectionSequence !== null
    ? preservedProjectionFailure
    : genericProjectionFailure;
}

function transportChanged(previous: TransportStatus | null, next: TransportStatus): boolean {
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

function reduceEvent(state: HostMirrorState, event: HostMirrorEvent): HostMirrorState {
  switch (event.type) {
    case 'hostConnectionChanged': {
      if (event.state.generation < state.hostConnection.generation) return state;
      const replaced = event.state.generation !== state.hostConnection.generation;
      const connected: HostMirrorState = {
        ...state,
        ...(replaced
          ? { ...hostSessionState(), hostScope: { hostGeneration: event.state.generation } }
          : {}),
        hostConnection: event.state,
        hostError: event.error,
      };
      return event.bootstrap ? applyBootstrap(connected, event.bootstrap) : connected;
    }
    case 'hostReconnectingChanged':
      return {
        ...state,
        hostReconnecting: event.reconnecting,
        ...(event.reconnecting ? { hostError: null } : {}),
      };
    case 'hostErrorChanged':
      return { ...state, hostError: event.error };
    case 'bootstrapStarted':
      return state.bootstrap.kind === 'ready'
        ? state
        : { ...state, bootstrap: { kind: 'loading' } };
    case 'bootstrapped':
      return applyBootstrap(state, event.boot);
    case 'bootstrapFailed':
      return state.bootstrap.kind === 'ready'
        ? state
        : { ...state, bootstrap: { kind: 'error', message: event.message } };
    case 'canonicalChanged': {
      const boot = selectBoot(state);
      if (!boot || canonicalAcceptance(state, event.canonical) !== 'applied') return state;
      return withBoot(state, {
        ...boot,
        canonical: reconcileCanonical(boot.canonical, event.canonical),
      });
    }
    case 'projectActivated': {
      const boot = selectBoot(state);
      const { canonical, projectState, recovered } = event.activation;
      const projectId = projectState.activeProjectId;
      // The Host numbers activations and edits of every Project in one sequence.
      if (
        !boot ||
        canonical.projectId !== projectId ||
        canonical.sequence <= boot.canonical.sequence
      )
        return state;
      const switched = boot.projectState.activeProjectId !== projectId;
      return {
        ...withBoot(state, {
          ...boot,
          canonical: reconcileCanonical(boot.canonical, canonical),
          projectState,
          recovered,
        }),
        lastActivation: { projectId, sequence: canonical.sequence },
        ...(switched ? { scoreSync: null, audition: { state: 'idle' } } : {}),
      };
    }
    case 'projectListChanged': {
      const boot = selectBoot(state);
      if (!boot) return state;
      return withBoot(state, {
        ...boot,
        projectState: {
          ...event.projectState,
          activeProjectId: boot.projectState.activeProjectId,
        },
      });
    }
    case 'projectSwitchingChanged':
      return { ...state, projectSwitching: event.switching };
    case 'projectErrorChanged':
      return state.projectError === event.error ? state : { ...state, projectError: event.error };
    case 'scoreSyncChanged': {
      const activeProjectId = selectBoot(state)?.projectState.activeProjectId;
      const { projectId } = event.status;
      if (!activeProjectId || projectId !== activeProjectId) return state;
      return { ...state, scoreSync: event.status };
    }
    case 'auditionChanged':
      return { ...state, audition: event.status };
    case 'historyRestoringChanged':
      return { ...state, historyRestoring: event.restoring };
    case 'runtimeStartupFinished':
      return { ...state, runtimeStarted: event.succeeded, runtimeStartupFinished: true };
    case 'runtimeProjectionChanged': {
      if (event.status.operationId < state.runtimeProjection.operationId) return state;
      const status: RuntimeProjectionStatus =
        event.status.lastErrorCode === 'timelineBusy'
          ? { ...event.status, state: 'queued', lastError: null }
          : event.status;
      return {
        ...state,
        runtimeProjection: status,
        runtimeProjectionFailure:
          status.state === 'failed' ? projectionFailureMessage(status) : null,
      };
    }
    case 'projectionRetryStarted':
      return {
        ...state,
        projectionRetrying: true,
        runtimeProjection: {
          ...state.runtimeProjection,
          state: 'queued',
          lastError: null,
          lastErrorCode: null,
        },
        runtimeProjectionFailure: null,
      };
    case 'projectionRetryFailed':
      return {
        ...state,
        runtimeProjection: {
          ...state.runtimeProjection,
          state: 'failed',
          lastError: null,
          lastErrorCode: 'retryFailed',
        },
        runtimeProjectionFailure:
          state.runtimeProjection.activeProjectionSequence !== null
            ? preservedProjectionFailure
            : genericProjectionFailure,
      };
    case 'projectionRetryFinished':
      return { ...state, projectionRetrying: false };
    case 'audioStatusChanged': {
      const { recording } = event.status;
      const stopPending = state.recordingStopPending && recording.active && !recording.processing;
      if (
        audioStatusEqual(state.audioStatus, event.status) &&
        stopPending === state.recordingStopPending
      )
        return state;
      return { ...state, audioStatus: event.status, recordingStopPending: stopPending };
    }
    case 'recordingCommandPendingChanged':
      return { ...state, recordingCommandPending: event.pending };
    case 'recordingStopAccepted': {
      // A Runtime that is still recording finishes the stop later. Its final
      // status may already have arrived.
      const { recording } = state.audioStatus;
      return {
        ...state,
        recordingStopPending:
          event.status.recording.active && recording.active && !recording.processing,
      };
    }
    case 'transportStatusChanged': {
      if (!event.status)
        return state.transportStatus === null && state.transportDisplayTick === 0
          ? state
          : { ...state, transportStatus: null, transportDisplayTick: 0 };
      // The Host repeats its status while nothing moves; keep the identity so
      // only a real change reaches the components that read it.
      const status = transportChanged(state.transportStatus, event.status)
        ? event.status
        : state.transportStatus;
      return status === state.transportStatus &&
        state.transportDisplayTick === event.status.timelineTick
        ? state
        : {
            ...state,
            transportStatus: status,
            transportDisplayTick: event.status.timelineTick,
          };
    }
    case 'transportTickDisplayed':
      return state.transportDisplayTick === event.tick
        ? state
        : { ...state, transportDisplayTick: event.tick };
    case 'rigStateChanged':
      return { ...state, rigState: event.state };
    case 'jobStatusChanged': {
      const previous = state.jobsById[event.status.id];
      if (previous && isTerminalJobState(previous.state)) return state;
      return {
        ...state,
        jobsById: { ...state.jobsById, [event.status.id]: event.status },
        ...(event.status.kind === 'audition' && state.foregroundJobId === event.status.id
          ? { foregroundJobId: null }
          : {}),
      };
    }
    case 'foregroundJobChanged': {
      if (
        state.foregroundJobId === event.jobId ||
        (event.jobId !== null && state.jobsById[event.jobId]?.kind === 'audition')
      )
        return state;
      return { ...state, foregroundJobId: event.jobId };
    }
    case 'browserAccessChanged':
      if (event.state.revision < state.browserAccess.revision) return state;
      return { ...state, browserAccess: event.state };
    case 'appUpdateChanged':
      return { ...state, appUpdate: { ...state.appUpdate, ...event.patch } };
  }
}

/** A new Project session starts a new scope, without what belonged to the previous one. */
function bindProjectScope(previous: HostMirrorState, next: HostMirrorState): HostMirrorState {
  const boot = selectBoot(next);
  const projectId = boot?.projectState.activeProjectId ?? null;
  const sessionId = boot?.canonical.session.sessionId ?? null;
  const { hostGeneration } = next.hostScope;
  const scope = previous.projectScope;
  if (
    scope.hostGeneration === hostGeneration &&
    scope.projectId === projectId &&
    scope.sessionId === sessionId
  )
    return next;
  return {
    ...next,
    projectScope: { generation: scope.generation + 1, hostGeneration, projectId, sessionId },
    historyRestoring: false,
    transportStatus: null,
    transportDisplayTick: 0,
  };
}

/** The only writer of the Host mirror. */
export function reduceHostMirror(state: HostMirrorState, event: HostMirrorEvent): HostMirrorState {
  const next = reduceEvent(state, event);
  return next === state ? state : bindProjectScope(state, next);
}
