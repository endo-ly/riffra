import type { AudioStatus, RuntimeProjectionStatus } from '@/model/generated';
import type { HostMirrorState } from './types';

/**
 * The AudioStatus the React layer holds before the native runtime reports a
 * real status. Use this whenever a status object is needed but the runtime is
 * unreachable or has not started yet; do not inline equivalent literals, they
 * drift from the production runtime's actual fields.
 */
function offlineAudioStatus(message = 'Native audio sidecar is not connected.'): AudioStatus {
  return {
    state: 'offline',
    driver: null,
    inputDevice: null,
    inputChannel: null,
    inputChannels: [],
    activeInputChannels: [],
    outputDevice: null,
    outputChannels: [],
    activeOutputChannels: [],
    sampleRate: null,
    bufferSize: null,
    roundTripMs: null,
    timelineTick: null,
    recording: {
      active: false,
      processing: false,
      cancelled: false,
      directory: null,
      sampleRate: null,
      samplesWritten: 0,
      droppedMidiEvents: 0,
      droppedBlocks: 0,
      missingSamples: 0,
      rawAttemptedSamples: 0,
      processedAttemptedSamples: 0,
      rawDroppedBlocks: 0,
      processedDroppedBlocks: 0,
      rawMissingSamples: 0,
      processedMissingSamples: 0,
      rawDropoutStartSample: null,
      rawDropoutEndSample: null,
      processedDropoutStartSample: null,
      processedDropoutEndSample: null,
      recoveryStatus: 'clean',
    },
    internalEffectMeters: [],
    midiInputs: [],
    midiOutputs: [],
    midiInputActive: false,
    midiMessages: 0,
    lastMidiNote: null,
    inputPeak: 0,
    outputPeak: 0,
    invalidSamples: 0,
    feedbackSuspected: false,
    previewing: false,
    instrumentPreviewing: false,
    muteReasons: 0,
    deviceSilenced: false,
    diagnostics: {
      realtime: {
        callbackCount: 0,
        callbackOverruns: 0,
        window: {
          durationMs: 1000,
          callbackCount: 0,
          overruns: 0,
          averageCallbackDurationUs: 0,
          maximumCallbackDurationUs: 0,
        },
      },
      trackLoads: [],
      clippedSamples: 0,
      liveMidiDrops: 0,
      graphRevision: 0,
      graphPublishCount: 0,
      trackCount: 0,
      instrumentRuntimeCount: 0,
      pluginCount: 0,
      maximumLatencySamples: 0,
      automationWarnings: [],
      projectionDurationMs: 0,
      audioEnvironmentRevision: 0,
      protocolErrors: 0,
      instrumentFaults: [],
    },
    message,
  };
}

/**
 * The AudioStatus held while the Audio Runtime is booting but has not reported
 * its first real status yet. Same shape as offline, with a `starting` state and
 * the startup message.
 */
function startingAudioStatus(): AudioStatus {
  return {
    ...offlineAudioStatus('Native audio sidecar is starting with the startup guard active.'),
    state: 'starting',
  };
}

const initialRuntimeProjectionStatus: RuntimeProjectionStatus = {
  state: 'idle',
  audition: false,
  operationId: 0,
  runningOperationId: null,
  targetProjectionSequence: null,
  targetSessionRevision: null,
  preparedSessionRevision: null,
  activeProjectionSequence: null,
  activeSessionRevision: null,
  activeDiagnostics: null,
  runtimeGeneration: 0,
  audioEnvironmentRevision: 0,
  targetAudioEnvironmentRevision: null,
  preparedAudioEnvironmentRevision: null,
  activeAudioEnvironmentRevision: null,
  queuedAtMs: null,
  startedAtMs: null,
  completedAtMs: null,
  lastNativeResponseAtMs: null,
  discardedPreparationCount: 0,
  lastError: null,
  lastErrorCode: null,
};

/** The state of a connection that has not reported anything yet. */
export function disconnectedMirrorState(): HostMirrorState {
  return {
    hostScope: { hostGeneration: 0 },
    projectScope: { generation: 0, hostGeneration: 0, projectId: null, sessionId: null },
    hostConnection: {
      mode: 'disconnected',
      generation: 0,
      dataRoot: null,
      instanceId: null,
      pid: null,
      reason: 'Host connection is being established',
    },
    hostReconnecting: false,
    hostError: null,
    ...hostSessionState(),
    browserAccess: { revision: 0, port: 8447, access: { mode: 'off' } },
    appUpdate: { availableVersion: null, postponed: false, installing: false },
  };
}

/** Everything a new Host connection starts without. */
export function hostSessionState() {
  return {
    bootstrap: { kind: 'idle' },
    lastActivation: null,
    projectSwitching: false,
    projectError: null,
    scoreSync: null,
    audition: { state: 'idle' },
    historyRestoring: false,
    runtimeStarted: false,
    runtimeStartupFinished: false,
    runtimeProjection: initialRuntimeProjectionStatus,
    runtimeProjectionFailure: null,
    projectionRetrying: false,
    audioStatus: startingAudioStatus(),
    recordingCommandPending: false,
    recordingStopPending: false,
    transportStatus: null,
    transportDisplayTick: 0,
    rigState: { rigs: [], activeRigId: null, lastPlayedRigId: null },
    jobsById: {},
    foregroundJobId: null,
    readModel: null,
  } satisfies Partial<HostMirrorState>;
}
