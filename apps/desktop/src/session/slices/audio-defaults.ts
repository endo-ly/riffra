import type { AudioStatus } from '@/model/generated';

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
      preLimiterPeak: 0,
      limiterGainReductionDb: 0,
      hardClipSamples: 0,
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
export function startingAudioStatus(): AudioStatus {
  return {
    ...offlineAudioStatus('Native audio sidecar is starting with the startup guard active.'),
    state: 'starting',
  };
}
