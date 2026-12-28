import type {
  ArrangementMutationResult,
  CreativeSession,
  EffectDevice,
  AudioMeterFrame,
  AudioStatus,
  AuditionStartParams,
  AuditionStatus,
  BackgroundJobStatus,
  InstrumentCollection,
  InstrumentLibraryItem,
  BootstrapState,
  BrowserAccessState,
  ClientCanonicalState,
  MissingDependency,
  RecordingAsset,
  RecordingStatus,
  RuntimeProjectionStatus,
  PluginEntry,
  HostConnectionState,
  InternalEffectType,
  NativeEffectAddSpec,
  ProjectActivationResult,
  RecordingFinalized,
  RigState,
  RuntimeStartupFinished,
  ScoreSyncStatus,
  TransportStatus,
  WorkState,
} from '@/model/generated';
import { defaultHistory, defaultSession, defaultWork } from '@/native/preview/fixtures';
import type { NativeApi } from '@/native/native-api';
import { asDeviceId } from '@/model/ids';
import { nativeApiMethodNames } from '@/native/preview/method-names';
import type { HostConnectionBootstrap } from '@/native/api/host-connection';
import type { HostConnectionChangedEvent } from '@/native/api/host-connection';
import type { HostOutput } from '@/native/output/host-output';

type ResponseValue = unknown | ((...arguments_: unknown[]) => unknown);

/** Catalog display name of one native effect, as the Host reports it. */
function nativeEffectName(effectType: InternalEffectType): string {
  switch (effectType.kind) {
    case 'eq':
      return 'EQ';
    case 'compressor':
      return 'Compressor';
    case 'gate':
      return 'Gate';
    case 'limiter':
      return 'Limiter';
    case 'utility':
      return 'Utility';
    case 'transient_shaper':
      return 'Transient Shaper';
    case 'filter':
      return 'Filter';
    case 'delay':
      return 'Delay';
    case 'phaser':
      return 'Phaser';
    case 'flanger':
      return 'Flanger';
    case 'tremolo':
      return 'Tremolo';
    case 'clipper':
      return 'Clipper';
    case 'saturator':
      return 'Saturator';
    case 'bitcrusher':
      return 'Bitcrusher';
    case 'reverb':
      return 'Reverb';
    case 'chorus':
      return 'Chorus';
  }
}

export interface FakeNativeApiOptions {
  bootstrapState?: Partial<BootstrapState>;
  atComputer?: boolean;
  output?: HostOutput | null;
  audio?: AudioStatus;
  recordings?: RecordingAsset[];
  plugins?: PluginEntry[];
  instruments?: InstrumentLibraryItem[];
  instrumentCollections?: InstrumentCollection[];
  missingDependencies?: MissingDependency[];
  rigState?: RigState;
  browserAccess?: BrowserAccessState;
  responses?: Partial<Record<keyof NativeApi, ResponseValue>>;
  failures?: Partial<Record<keyof NativeApi, Error>>;
  hostConnection?: Partial<HostConnectionState>;
}

export function fakeAudioStatus(overrides: Partial<AudioStatus> = {}): AudioStatus {
  const recording: RecordingStatus = {
    active: false,
    processing: false,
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
    cancelled: false,
    ...overrides.recording,
  };
  return {
    state: 'ready',
    driver: 'Fake Driver',
    inputDevice: 'Input 1',
    inputChannel: 0,
    inputChannels: [{ index: 0, name: 'Input 1' }],
    activeInputChannels: [0],
    outputDevice: 'Output 1',
    outputChannels: [
      { index: 0, name: 'Output 1' },
      { index: 1, name: 'Output 2' },
    ],
    activeOutputChannels: [0, 1],
    sampleRate: 48_000,
    bufferSize: 480,
    roundTripMs: 8,
    timelineTick: null,
    internalEffectMeters: [],
    recording,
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
    message: 'Fake audio supervisor is ready.',
    ...overrides,
  };
}

interface EventPayloads {
  onHostConnectionChanged: HostConnectionChangedEvent;
  onBrowserAccessChanged: BrowserAccessState;
  onRuntimeStartupFinished: RuntimeStartupFinished;
  onAudioStatus: AudioStatus;
  onCanonicalStateChanged: ClientCanonicalState;
  onProjectStateChanged: BootstrapState['projectState'];
  onProjectActivated: ProjectActivationResult;
  onAudioMeters: AudioMeterFrame;
  onTransportStatus: TransportStatus;
  onRuntimeProjectionStatus: RuntimeProjectionStatus;
  onRuntimeRestarted: number;
  onRecordingFinalized: RecordingFinalized;
  onScoreSyncStatusChanged: ScoreSyncStatus;
  onRigStateChanged: RigState;
  onAuditionStatusChanged: AuditionStatus;
  onJobStatusChanged: BackgroundJobStatus;
}

class FakeNativeControls {
  readonly calls: string[] = [];
  atComputer: boolean;
  output: HostOutput | null;
  readonly emergencyMuteRequests: boolean[] = [];
  audio: AudioStatus;
  runtimeProjection: RuntimeProjectionStatus;
  recordings: RecordingAsset[];
  plugins: PluginEntry[];
  instruments: InstrumentLibraryItem[];
  instrumentCollections: InstrumentCollection[];
  bootstrapState: BootstrapState;
  hostConnectionState: HostConnectionState;
  browserAccessState: BrowserAccessState;
  missing: MissingDependency[];
  rigState: RigState;
  audition: AuditionStatus;

  private readonly responses = new Map<keyof NativeApi, ResponseValue>();
  private readonly failures = new Map<keyof NativeApi, Error>();
  private readonly listeners = new Map<keyof EventPayloads, Set<(value: never) => void>>();
  private readonly jobs = new Map<string, BackgroundJobStatus>();
  private jobSequence = 0;
  private canonicalSequence = 0;
  private rigSequence = 0;

  constructor(options: FakeNativeApiOptions = {}) {
    this.atComputer = options.atComputer ?? true;
    this.output = options.output ?? null;
    this.audio = options.audio ?? fakeAudioStatus();
    this.recordings = options.recordings ?? [];
    this.plugins = options.plugins ?? [];
    this.missing = options.missingDependencies ?? [];
    this.rigState = options.rigState ?? { rigs: [], activeRigId: null, lastPlayedRigId: null };
    this.audition = { state: 'idle' };
    this.bootstrapState = mergeBootstrap(options.bootstrapState);
    this.canonicalSequence = this.bootstrapState.canonical.sequence;
    this.instruments = options.instruments ?? defaultInstrumentLibraryItems();
    this.instrumentCollections = options.instrumentCollections ?? [];
    this.hostConnectionState = {
      ...this.bootstrapState.hostConnection,
      ...options.hostConnection,
    };
    this.browserAccessState = options.browserAccess ?? {
      revision: 0,
      port: 8447,
      access: { mode: 'off' },
    };
    this.bootstrapState = {
      ...this.bootstrapState,
      hostConnection: this.hostConnectionState,
    };
    this.runtimeProjection = {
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
      runtimeGeneration: 1,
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
    for (const [name, response] of Object.entries(options.responses ?? {})) {
      this.responses.set(name as keyof NativeApi, response);
    }
    for (const [name, error] of Object.entries(options.failures ?? {})) {
      if (error) this.failures.set(name as keyof NativeApi, error);
    }
    // Native API methods and test controls can be passed as callbacks.
    for (const property of Object.getOwnPropertyNames(FakeNativeControls.prototype)) {
      if (property === 'constructor') continue;
      const value = Reflect.get(this, property);
      if (typeof value === 'function') Reflect.set(this, property, value.bind(this));
    }
  }

  onHostConnectionChanged(
    callback: Parameters<NativeApi['onHostConnectionChanged']>[0],
  ): Promise<() => void> {
    this.recordCall('onHostConnectionChanged');
    return Promise.resolve(this.subscribe('onHostConnectionChanged', callback));
  }

  onBrowserAccessChanged(
    callback: Parameters<NativeApi['onBrowserAccessChanged']>[0],
  ): Promise<() => void> {
    this.recordCall('onBrowserAccessChanged');
    return Promise.resolve(this.subscribe('onBrowserAccessChanged', callback));
  }

  onRuntimeStartupFinished(
    callback: Parameters<NativeApi['onRuntimeStartupFinished']>[0],
  ): Promise<() => void> {
    this.recordCall('onRuntimeStartupFinished');
    return Promise.resolve(this.subscribe('onRuntimeStartupFinished', callback));
  }

  onAudioStatus(callback: Parameters<NativeApi['onAudioStatus']>[0]) {
    this.recordCall('onAudioStatus');
    return this.subscribe('onAudioStatus', callback);
  }
  onCanonicalStateChanged(callback: Parameters<NativeApi['onCanonicalStateChanged']>[0]) {
    this.recordCall('onCanonicalStateChanged');
    return this.subscribe('onCanonicalStateChanged', callback);
  }
  onProjectStateChanged(callback: Parameters<NativeApi['onProjectStateChanged']>[0]) {
    this.recordCall('onProjectStateChanged');
    return this.subscribe('onProjectStateChanged', callback);
  }
  onProjectActivated(callback: Parameters<NativeApi['onProjectActivated']>[0]) {
    this.recordCall('onProjectActivated');
    return this.subscribe('onProjectActivated', callback);
  }
  onAudioMeters(callback: Parameters<NativeApi['onAudioMeters']>[0]) {
    this.recordCall('onAudioMeters');
    return this.subscribe('onAudioMeters', callback);
  }
  onTransportStatus(callback: Parameters<NativeApi['onTransportStatus']>[0]) {
    this.recordCall('onTransportStatus');
    return this.subscribe('onTransportStatus', callback);
  }
  onRuntimeProjectionStatus(callback: Parameters<NativeApi['onRuntimeProjectionStatus']>[0]) {
    this.recordCall('onRuntimeProjectionStatus');
    return this.subscribe('onRuntimeProjectionStatus', callback);
  }
  onRuntimeRestarted(callback: Parameters<NativeApi['onRuntimeRestarted']>[0]) {
    this.recordCall('onRuntimeRestarted');
    return this.subscribe('onRuntimeRestarted', callback);
  }
  onRecordingFinalized(callback: Parameters<NativeApi['onRecordingFinalized']>[0]) {
    this.recordCall('onRecordingFinalized');
    return this.subscribe('onRecordingFinalized', callback);
  }
  onScoreSyncStatusChanged(callback: Parameters<NativeApi['onScoreSyncStatusChanged']>[0]) {
    this.recordCall('onScoreSyncStatusChanged');
    return this.subscribe('onScoreSyncStatusChanged', callback);
  }
  onRigStateChanged(callback: Parameters<NativeApi['onRigStateChanged']>[0]) {
    this.recordCall('onRigStateChanged');
    return this.subscribe('onRigStateChanged', callback);
  }
  onAuditionStatusChanged(callback: Parameters<NativeApi['onAuditionStatusChanged']>[0]) {
    this.recordCall('onAuditionStatusChanged');
    return this.subscribe('onAuditionStatusChanged', callback);
  }
  onJobStatusChanged(callback: Parameters<NativeApi['onJobStatusChanged']>[0]) {
    this.recordCall('onJobStatusChanged');
    return this.subscribe('onJobStatusChanged', callback);
  }
  private recordCall(name: keyof NativeApi): void {
    this.calls.push(String(name));
  }

  private instrumentById(instrumentId: string): InstrumentLibraryItem {
    const instrument = this.instruments.find((item) => item.id === instrumentId);
    if (!instrument) throw new Error(`instrument was not found: ${instrumentId}`);
    return instrument;
  }

  private replaceInstrument(instrument: InstrumentLibraryItem): void {
    this.instruments = this.instruments.map((item) =>
      item.id === instrument.id ? instrument : item,
    );
  }

  /** Answers a mutation the way the Host does: the given session with the next canonical sequence. */
  mutationResult(
    session: CreativeSession,
    createdEntityIds: ArrangementMutationResult['createdEntityIds'] = {},
    work: WorkState = this.bootstrapState.canonical.work,
  ): ArrangementMutationResult {
    return {
      canonical: {
        ...this.bootstrapState.canonical,
        session,
        work,
        sequence: ++this.canonicalSequence,
      },
      createdEntityIds,
      projection: { state: 'notRequired' },
    };
  }

  setResponse<K extends keyof NativeApi>(name: K, response: ResponseValue): void {
    this.responses.set(name, response);
  }

  setFailure<K extends keyof NativeApi>(name: K, error: Error | null): void {
    if (error) this.failures.set(name, error);
    else this.failures.delete(name);
  }

  setAudioState(state: AudioStatus['state'], extra: Partial<AudioStatus> = {}): void {
    this.audio = { ...this.audio, state, ...extra };
  }

  emitRuntimeStartupFinished(succeeded = this.bootstrapState.runtimeStarted): void {
    const event = { succeeded };
    this.emit('onRuntimeStartupFinished', event);
  }

  emitRuntimeRestarted(generation = 2): void {
    this.emit('onRuntimeRestarted', generation);
  }

  emitRuntimeProjectionStatus(status: RuntimeProjectionStatus): void {
    this.runtimeProjection = status;
    this.emit('onRuntimeProjectionStatus', status);
  }

  emitRecordingFinalized(event: RecordingFinalized): void {
    this.emit('onRecordingFinalized', event);
  }

  emitAuditionStatus(status: AuditionStatus): void {
    this.audition = status;
    this.emit('onAuditionStatusChanged', status);
  }

  emitTransportStatus(status: Partial<TransportStatus> = {}): void {
    const next: TransportStatus = {
      state: 'stopped',
      revision: 0,
      timelineTick: 0,
      timelineSample: 0,
      audioClockSample: 0,
      sampleRate: 48_000,
      appliedCommandSequence: 0,
      recordingPhase: 'idle',
      recordingStartTick: 0,
      recordingPassOrdinal: 0,
      armedTrackIds: [],
      instrumentFaults: [],
      clockGeneration: 0,
      discontinuity: 0,
      ...status,
    };
    this.emit('onTransportStatus', next);
  }

  private emitRigState(): void {
    this.emit('onRigStateChanged', this.rigState);
  }

  emitAudioStatus(status: AudioStatus): void {
    this.audio = status;
    this.emit('onAudioStatus', status);
  }

  emitCanonicalStateChanged(state: ClientCanonicalState): void {
    this.bootstrapState = {
      ...this.bootstrapState,
      canonical: state,
    };
    this.emit('onCanonicalStateChanged', state);
  }

  emitProjectStateChanged(state: BootstrapState['projectState']): void {
    this.bootstrapState = { ...this.bootstrapState, projectState: state };
    this.emit('onProjectStateChanged', state);
  }

  emitProjectActivated(result: ProjectActivationResult): void {
    this.bootstrapState = {
      ...this.bootstrapState,
      canonical: result.canonical,
      projectState: result.projectState,
      recovered: result.recovered,
    };
    this.emit('onProjectActivated', result);
  }

  emitHostConnectionChanged(
    state: Partial<HostConnectionState> & Pick<HostConnectionState, 'generation'>,
    bootstrap: BootstrapState | null = this.bootstrapState,
  ): void {
    this.hostConnectionState = { ...this.hostConnectionState, ...state };
    this.bootstrapState = {
      ...this.bootstrapState,
      hostConnection: this.hostConnectionState,
    };
    const event = { state: this.hostConnectionState, bootstrap };
    this.emit('onHostConnectionChanged', event);
  }

  emitBrowserAccessChanged(state: BrowserAccessState): void {
    this.emit('onBrowserAccessChanged', state);
  }

  dispatch(name: keyof NativeApi, arguments_: unknown[]): Promise<unknown> {
    const response = this.respond(name, arguments_);
    // The Host announces these changes itself, whichever command caused them.
    if (audioStatusCommandNames.has(name))
      return response.then((value) => {
        const status =
          name === 'stopArrangeRecording'
            ? (value as { audio: AudioStatus } | undefined)?.audio
            : (value as AudioStatus | undefined);
        if (status) this.emitAudioStatus(status);
        return value;
      });
    if (name === 'startAudition' || name === 'stopAudition')
      return response.then((value) => {
        this.emitAuditionStatus(value as AuditionStatus);
        return value;
      });
    return response;
  }

  private respond(name: keyof NativeApi, arguments_: unknown[]): Promise<unknown> {
    this.recordCall(name);
    const failure = this.failures.get(name);
    if (failure) return Promise.reject(failure);
    const configured = this.responses.get(name);
    if (configured !== undefined) {
      return Promise.resolve(
        typeof configured === 'function'
          ? (configured as (...values: unknown[]) => unknown)(...arguments_)
          : configured,
      );
    }

    switch (name) {
      case 'bootstrap':
        return Promise.resolve(this.bootstrapState);
      case 'listPlugins':
        return Promise.resolve(this.plugins);
      case 'listInstruments':
        return Promise.resolve(this.instruments);
      case 'setInstrumentFavorite': {
        const [instrumentId, favorite] = arguments_ as [string, boolean];
        const instrument = this.instrumentById(instrumentId);
        const updated = { ...instrument, favorite };
        this.replaceInstrument(updated);
        return Promise.resolve(updated);
      }
      case 'setInstrumentCategoryOverride': {
        const [instrumentId, category] = arguments_ as [string, string | null];
        const instrument = this.instrumentById(instrumentId);
        const updated = { ...instrument, category: category ?? instrument.defaultCategory };
        this.replaceInstrument(updated);
        return Promise.resolve(updated);
      }
      case 'setInstrumentUserTags': {
        const [instrumentId, tags] = arguments_ as [string, string[]];
        const instrument = this.instrumentById(instrumentId);
        const userTags = Array.from(
          new Map(tags.map((tag) => [tag.trim().toLocaleLowerCase(), tag.trim()])).values(),
        ).filter(Boolean);
        const tagsWithDefaults = Array.from(
          new Map(
            [...instrument.defaultTags, ...userTags].map((tag) => [tag.toLocaleLowerCase(), tag]),
          ).values(),
        );
        const updated = { ...instrument, userTags, tags: tagsWithDefaults };
        this.replaceInstrument(updated);
        return Promise.resolve(updated);
      }
      case 'listInstrumentCategories': {
        const categories = [
          ...new Set(
            this.instruments
              .filter((instrument) => instrument.origin === 'builtIn')
              .map((instrument) => instrument.defaultCategory),
          ),
        ];
        return Promise.resolve(
          categories.includes('Other') ? categories : [...categories, 'Other'],
        );
      }
      case 'listInstrumentCollections':
        return Promise.resolve(this.instrumentCollections);
      case 'createInstrumentCollection': {
        const [name] = arguments_ as [string];
        const collection = {
          id: Math.max(0, ...this.instrumentCollections.map((item) => item.id)) + 1,
          name: name.trim(),
        };
        this.instrumentCollections = [...this.instrumentCollections, collection];
        return Promise.resolve(collection);
      }
      case 'renameInstrumentCollection': {
        const [id, name] = arguments_ as [number, string];
        const collection = this.instrumentCollections.find((item) => item.id === id);
        if (!collection) return Promise.reject(new Error('instrument collection was not found'));
        const updated = { ...collection, name: name.trim() };
        this.instrumentCollections = this.instrumentCollections.map((item) =>
          item.id === id ? updated : item,
        );
        return Promise.resolve(updated);
      }
      case 'deleteInstrumentCollection': {
        const [id] = arguments_ as [number];
        this.instrumentCollections = this.instrumentCollections.filter((item) => item.id !== id);
        this.instruments = this.instruments.map((instrument) => ({
          ...instrument,
          collectionIds: instrument.collectionIds.filter((collectionId) => collectionId !== id),
        }));
        return Promise.resolve(undefined);
      }
      case 'setInstrumentCollectionMembership': {
        const [collectionId, instrumentId, included] = arguments_ as [number, string, boolean];
        const instrument = this.instrumentById(instrumentId);
        const collectionIds = included
          ? Array.from(new Set([...instrument.collectionIds, collectionId])).sort((a, b) => a - b)
          : instrument.collectionIds.filter((id) => id !== collectionId);
        const updated = { ...instrument, collectionIds };
        this.replaceInstrument(updated);
        return Promise.resolve(updated);
      }
      case 'previewInstrument':
        this.audio = { ...this.audio, previewing: true, instrumentPreviewing: true };
        return Promise.resolve(this.audio);
      case 'stopInstrumentPreview':
        this.audio = { ...this.audio, instrumentPreviewing: false };
        return Promise.resolve(this.audio);
      case 'openPluginAudition':
        return Promise.resolve(this.audio);
      case 'stopPreview':
        this.audio = { ...this.audio, previewing: false, instrumentPreviewing: false };
        return Promise.resolve(this.audio);
      case 'getHostConnectionState':
        return Promise.resolve(this.hostConnectionState);
      case 'getBrowserAccessState':
        return Promise.resolve(this.browserAccessState);
      case 'reconnectHost': {
        this.hostConnectionState = {
          ...this.hostConnectionState,
          mode: 'attached',
          generation: this.hostConnectionState.generation + 1,
          reason: null,
        };
        this.bootstrapState = {
          ...this.bootstrapState,
          hostConnection: this.hostConnectionState,
        };
        const event: HostConnectionChangedEvent = {
          state: this.hostConnectionState,
          bootstrap: this.bootstrapState,
        };
        this.emit('onHostConnectionChanged', event);
        return Promise.resolve({
          state: this.hostConnectionState,
          bootstrap: this.bootstrapState,
        } as HostConnectionBootstrap);
      }
      case 'listRenders':
        return Promise.resolve([]);
      case 'exportRender': {
        const [renderId, outputPath] = arguments_ as [string, string];
        return Promise.resolve({ renderId, sourcePath: '', outputPath, fileCount: 1 });
      }
      case 'cleanRender': {
        const [renderId] = arguments_ as [string];
        return Promise.resolve({ renderId, deletedFileCount: 0 });
      }
      case 'getInstrumentMidiSettings': {
        const [trackId] = arguments_ as [string];
        const track = this.bootstrapState.canonical.session.arrangement.tracks.find(
          (item) => item.id === trackId,
        );
        return Promise.resolve({
          trackId,
          instrumentId: track?.instrument?.id ?? null,
          settings: track?.instrument?.midi ?? {
            transposeSemitones: 0,
            playableNotes: null,
            keyswitches: [],
          },
          warnings: [],
        });
      }
      case 'listHistory': {
        const history = this.bootstrapState.canonical.history;
        return Promise.resolve({
          entries: [history.head],
          head: history.head.number,
          scoreBase: history.scoreBase,
        });
      }
      case 'diffHistory': {
        const head = this.bootstrapState.canonical.history.head;
        return Promise.resolve({
          from: head,
          to: head,
          ppq: this.bootstrapState.canonical.session.arrangement.timebase.ppq,
          changes: [],
          groups: [],
        });
      }
      case 'getVisualSnapshot':
        return Promise.resolve(null);
      case 'exportVisual':
        return Promise.resolve({ path: String(arguments_[0]) });
      case 'listProjects':
      case 'renameProject':
        return Promise.resolve(this.bootstrapState.projectState);
      case 'deleteProject': {
        const [projectId] = arguments_ as [string];
        const projectState = {
          ...this.bootstrapState.projectState,
          projects: this.bootstrapState.projectState.projects.filter(
            (project) => project.projectId !== projectId,
          ),
        };
        this.emitProjectStateChanged(projectState);
        return Promise.resolve(projectState);
      }
      case 'createProject':
      case 'openProject':
      case 'importScore':
      case 'importProject':
        return Promise.resolve({
          projectState: this.bootstrapState.projectState,
          canonical: this.bootstrapState.canonical,
          recovered: this.bootstrapState.recovered,
        });
      case 'listRecordings':
        return Promise.resolve(this.recordings);
      case 'searchLibrary':
        return Promise.resolve([]);
      case 'getMissingDependencies':
        return Promise.resolve(this.missing);
      case 'probeAudioDevices':
        return Promise.resolve({ drivers: [], refreshedAtMs: 1, message: 'fake' });
      case 'probeDeviceChannels':
        return Promise.resolve({ inputChannels: [], outputChannels: [] });
      case 'getRigState':
        return Promise.resolve(this.rigState);
      case 'createRig': {
        const [name, channelIndex] = arguments_ as [string, number];
        const rig: RigState['rigs'][number] = {
          id: `rig:test-${++this.rigSequence}`,
          name: name.trim(),
          audioInput: { channelIndex },
          effects: [],
          gainDb: 0,
        };
        this.rigState = { ...this.rigState, rigs: [...this.rigState.rigs, rig] };
        this.emitRigState();
        return Promise.resolve(this.rigState);
      }
      case 'updateRig': {
        const [rigId, patch] = arguments_ as [
          string,
          { name?: string; channelIndex?: number; gainDb?: number },
        ];
        this.rigState = {
          ...this.rigState,
          rigs: this.rigState.rigs.map((rig) =>
            rig.id !== rigId
              ? rig
              : {
                  ...rig,
                  name: patch.name ?? rig.name,
                  audioInput:
                    patch.channelIndex === undefined
                      ? rig.audioInput
                      : { channelIndex: patch.channelIndex },
                  gainDb: patch.gainDb ?? rig.gainDb,
                },
          ),
        };
        this.emitRigState();
        return Promise.resolve(this.rigState);
      }
      case 'duplicateRig': {
        const [rigId] = arguments_ as [string];
        const source = this.rigState.rigs.find((rig) => rig.id === rigId);
        if (!source) return Promise.reject(new Error('rig was not found'));
        const duplicate = {
          ...source,
          id: `rig:test-${++this.rigSequence}`,
          name: `${source.name} copy`,
          effects: source.effects.map((effect, index) => ({
            ...effect,
            id: asDeviceId(`effect:test-${this.rigSequence}-${index}`),
          })),
        };
        this.rigState = { ...this.rigState, rigs: [...this.rigState.rigs, duplicate] };
        this.emitRigState();
        return Promise.resolve(this.rigState);
      }
      case 'deleteRig': {
        const [rigId] = arguments_ as [string];
        this.rigState = {
          rigs: this.rigState.rigs.filter((rig) => rig.id !== rigId),
          activeRigId: this.rigState.activeRigId === rigId ? null : this.rigState.activeRigId,
          lastPlayedRigId:
            this.rigState.lastPlayedRigId === rigId ? null : this.rigState.lastPlayedRigId,
        };
        this.emitRigState();
        return Promise.resolve(this.rigState);
      }
      case 'addRigEffect': {
        const [rigId, source] = arguments_ as [
          string,
          { pluginPath: string } | { native: NativeEffectAddSpec },
        ];
        const added: EffectDevice =
          'pluginPath' in source
            ? {
                id: asDeviceId(`effect:test-${++this.rigSequence}`),
                name: source.pluginPath.replace(/^.*[\\/]/, '').replace(/\.vst3$/i, ''),
                bypassed: false,
                source: {
                  type: 'vst3',
                  path: source.pluginPath,
                  parameterValues: [],
                  disabledPlaceholder: false,
                },
              }
            : {
                id: asDeviceId(`effect:test-${++this.rigSequence}`),
                name: source.native.name ?? nativeEffectName(source.native.effectType),
                bypassed: false,
                source: {
                  type: 'internal',
                  effectType: source.native.effectType,
                  params: source.native.params ?? {},
                },
              };
        this.rigState = {
          ...this.rigState,
          rigs: this.rigState.rigs.map((item) =>
            item.id !== rigId ? item : { ...item, effects: [...item.effects, added] },
          ),
        };
        this.emitRigState();
        return Promise.resolve(this.rigState);
      }
      case 'removeRigEffect': {
        const [rigId, deviceId] = arguments_ as [string, string];
        this.rigState = {
          ...this.rigState,
          rigs: this.rigState.rigs.map((rig) =>
            rig.id !== rigId
              ? rig
              : { ...rig, effects: rig.effects.filter((effect) => effect.id !== deviceId) },
          ),
        };
        this.emitRigState();
        return Promise.resolve(this.rigState);
      }
      case 'moveRigEffect': {
        const [rigId, orderedDeviceIds] = arguments_ as [string, string[]];
        this.rigState = {
          ...this.rigState,
          rigs: this.rigState.rigs.map((rig) =>
            rig.id !== rigId
              ? rig
              : {
                  ...rig,
                  effects: orderedDeviceIds.flatMap((id) =>
                    rig.effects.filter((effect) => effect.id === id),
                  ),
                },
          ),
        };
        this.emitRigState();
        return Promise.resolve(this.rigState);
      }
      case 'setRigEffectBypassed': {
        const [rigId, deviceId, bypassed] = arguments_ as [string, string, boolean];
        this.rigState = {
          ...this.rigState,
          rigs: this.rigState.rigs.map((rig) =>
            rig.id !== rigId
              ? rig
              : {
                  ...rig,
                  effects: rig.effects.map((effect) =>
                    effect.id === deviceId ? { ...effect, bypassed } : effect,
                  ),
                },
          ),
        };
        this.emitRigState();
        return Promise.resolve(this.rigState);
      }
      case 'setPluginOwnScore': {
        const [pluginId, playsOwnScore] = arguments_ as [string, boolean];
        const current = this.plugins.find((item) => item.id === pluginId);
        if (!current) return Promise.reject(new Error(`plugin ID is not registered: ${pluginId}`));
        const updated = { ...current, playsOwnScore };
        this.plugins = this.plugins.map((item) => (item.id === pluginId ? updated : item));
        return Promise.resolve(updated);
      }
      case 'setPluginRealtimeWarmUp': {
        const [pluginId, warmUpSeconds] = arguments_ as [string, number | null];
        if (
          warmUpSeconds !== null &&
          (!Number.isFinite(warmUpSeconds) || warmUpSeconds < 0 || warmUpSeconds > 60)
        ) {
          return Promise.reject(new Error('warm-up must be between 0 and 60 seconds'));
        }
        const current = this.plugins.find((item) => item.id === pluginId);
        if (!current) return Promise.reject(new Error(`plugin ID is not registered: ${pluginId}`));
        const updated = { ...current, realtimeWarmUpSeconds: warmUpSeconds };
        this.plugins = this.plugins.map((item) => (item.id === pluginId ? updated : item));
        return Promise.resolve(updated);
      }
      case 'listRigEffectParameters': {
        const [rigId, deviceId] = arguments_ as [string, string];
        const rig = this.rigState.rigs.find((item) => item.id === rigId);
        const effect = rig?.effects.find((item) => item.id === deviceId);
        if (!effect || effect.source.type !== 'internal') return Promise.resolve([]);
        return Promise.resolve(
          Object.entries(effect.source.params).map(([id, value], index) => ({
            parameterId: id,
            index,
            name: id,
            value: typeof value === 'number' ? 0.5 : value === true ? 1 : 0,
            defaultValue: 0.5,
            automatable: true,
            displayValue: String(value),
            label: '',
            discrete: typeof value !== 'number',
            stepCount: typeof value === 'boolean' ? 2 : 0,
            choices: [],
            nativeValue: value,
            unit: typeof value === 'boolean' ? 'bool' : 'db',
            min: typeof value === 'number' ? -24 : null,
            max: typeof value === 'number' ? 24 : null,
          })),
        );
      }
      case 'setRigNativeEffectParams': {
        const [rigId, deviceId, params, effectType] = arguments_ as [
          string,
          string,
          Record<string, number | boolean | string>,
          EffectDevice['source'] extends { type: 'internal'; effectType: infer T } ? T : never,
        ];
        this.rigState = {
          ...this.rigState,
          rigs: this.rigState.rigs.map((rig) =>
            rig.id !== rigId
              ? rig
              : {
                  ...rig,
                  effects: rig.effects.map((effect) =>
                    effect.id === deviceId && effect.source.type === 'internal'
                      ? {
                          ...effect,
                          source: {
                            ...effect.source,
                            ...(effectType ? { effectType } : {}),
                            params: { ...effect.source.params, ...params },
                          },
                        }
                      : effect,
                  ),
                },
          ),
        };
        this.emitRigState();
        return Promise.resolve(this.rigState);
      }
      case 'startRig': {
        const [rigId] = arguments_ as [string];
        if (!this.rigState.rigs.some((rig) => rig.id === rigId))
          return Promise.reject(new Error('rig was not found'));
        this.rigState = { ...this.rigState, activeRigId: rigId, lastPlayedRigId: rigId };
        this.emitRigState();
        return Promise.resolve(this.rigState);
      }
      case 'stopRig':
        this.rigState = { ...this.rigState, activeRigId: null };
        this.emitRigState();
        return Promise.resolve(this.rigState);
      case 'openRigEditor':
        return Promise.resolve(undefined);
      case 'getAudioStatus':
        return Promise.resolve(this.audio);
      case 'retryRuntimeProjection':
        return Promise.resolve(this.runtimeProjection);
      case 'getRuntimeProjectionStatus':
        return Promise.resolve(this.runtimeProjection);
      case 'setEmergencyMute': {
        const muted = Boolean(arguments_[0]);
        this.emergencyMuteRequests.push(muted);
        const muteReasons = muted ? this.audio.muteReasons | 1 : this.audio.muteReasons & ~1;
        this.audio = {
          ...this.audio,
          muteReasons,
          state: muteReasons !== 0 ? 'muted' : 'ready',
        };
        return Promise.resolve(this.audio);
      }
      case 'resetFeedbackProtection':
        this.audio = { ...this.audio, feedbackSuspected: false, state: 'ready' };
        return Promise.resolve(this.audio);
      case 'resetOutputOverload': {
        const muteReasons = this.audio.muteReasons & ~16;
        this.audio = {
          ...this.audio,
          muteReasons,
          state: muteReasons !== 0 ? 'muted' : 'ready',
        };
        return Promise.resolve(this.audio);
      }
      case 'startScanJob':
        return Promise.resolve(this.completedJob('scan', { plugins: this.plugins, issues: [] }));
      case 'startAudition': {
        const { revision, range } = arguments_[0] as AuditionStartParams;
        if (typeof revision !== 'number') {
          return Promise.reject(new Error('fake startAudition expects a resolved revision number'));
        }
        if (!('startTick' in range)) {
          return Promise.reject(new Error('fake startAudition expects a tick range'));
        }
        this.audition = { state: 'live', revision, range };
        return Promise.resolve(this.audition);
      }
      case 'stopAudition':
        this.audition = { state: 'idle' };
        return Promise.resolve(this.audition);
      case 'cancelBackgroundJob':
        return Promise.resolve(this.jobs.get(String(arguments_[0])) ?? null);
      case 'exportProject':
      case 'importMidiFile':
      case 'importMidiBytes':
      case 'analyzeAsset':
      case 'checkForAppUpdate':
      case 'sendMidiToTrack':
      case 'setLiveMidiTarget':
      case 'panicMidiTrack':
      case 'updateLibraryAsset':
      case 'tagRecording':
        return Promise.resolve(null);
      default:
        break;
    }

    if (name === 'stopArrangeRecording') {
      return Promise.resolve({
        canonical: this.mutationResult(this.bootstrapState.canonical.session).canonical,
        audio: this.audio,
        projection: { state: 'notRequired' },
        finalization: { state: 'notRequired' },
      });
    }
    if (arrangementMutationMethodNames.has(name))
      return Promise.resolve(this.mutationResult(this.bootstrapState.canonical.session));
    if (audioMethodNames.has(name)) return Promise.resolve(this.audio);
    if (voidMethodNames.has(name)) return Promise.resolve(undefined);
    throw new Error(`Unconfigured NativeApi method: ${String(name)}`);
  }

  private subscribe<K extends keyof EventPayloads>(
    name: K,
    callback: (value: EventPayloads[K]) => void,
  ): () => void {
    let listeners = this.listeners.get(name);
    if (!listeners) {
      listeners = new Set();
      this.listeners.set(name, listeners);
    }
    const listener = callback as (value: never) => void;
    listeners.add(listener);
    return () => {
      listeners.delete(listener);
      if (listeners.size === 0 && this.listeners.get(name) === listeners)
        this.listeners.delete(name);
    };
  }
  private emit<K extends keyof EventPayloads>(name: K, value: EventPayloads[K]): void {
    this.listeners.get(name)?.forEach((listener) => listener(value as never));
  }

  private completedJob(kind: 'scan', result: unknown) {
    const id = `job:${kind}:${++this.jobSequence}`;
    const job = {
      kind,
      id,
      state: 'completed',
      message: 'completed',
      result,
    } as BackgroundJobStatus;
    this.jobs.set(id, job);
    this.emit('onJobStatusChanged', job);
    return job;
  }
}

export type FakeNativeApi = NativeApi & Omit<FakeNativeControls, 'dispatch'>;

export function createFakeNativeApi(options: FakeNativeApiOptions = {}): FakeNativeApi {
  const controls = new FakeNativeControls(options);
  const methods = Object.fromEntries(
    nativeApiMethodNames.map((name) => {
      const event = name.startsWith('on') ? Reflect.get(controls, name) : undefined;
      return [
        name,
        typeof event === 'function' ? event : (...args: unknown[]) => controls.dispatch(name, args),
      ];
    }),
  );
  return Object.assign(controls, methods) as unknown as FakeNativeApi;
}

const arrangementMutationMethodNames = new Set<keyof NativeApi>([
  'setMasterGainDb',
  'setRenderSettings',
  'relinkMissingDependency',
  'undoSession',
  'redoSession',
  'restoreHistory',
  'updateSessionSettings',
  'disableMissingPlugin',
  'replaceMissingTrackPlugin',
  'addAudioClipToArrangement',
  'addMidiClipToArrangement',
  'createMidiClip',
  'updateAudioClip',
  'updateMidiClip',
  'removeTimelineClips',
  'trimAudioClip',
  'splitAudioClip',
  'duplicateAudioClip',
  'moveAudioClips',
  'moveMidiClips',
  'trimMidiClip',
  'mergeAudioClips',
  'createInstrumentTrack',
  'mergeMidiClips',
  'splitMidiClip',
  'duplicateMidiClip',
  'pasteTimelineClips',
  'crossfadeAudioClips',
  'addTrack',
  'updateTrack',
  'setAutomation',
  'setTrackAudioInput',
  'setTrackMidiInput',
  'applyInstrument',
  'setInstrumentMidiSettings',
  'setTrackVst3Instrument',
  'clearTrackInstrument',
  'addMixBus',
  'updateMixBus',
  'removeMixBus',
  'setTrackOutput',
  'addSend',
  'updateSend',
  'removeSend',
  'addSidechainSend',
  'updateSidechainSend',
  'removeSidechainSend',
  'addEffect',
  'setNativeEffectParams',
  'removeEffect',
  'reorderEffects',
  'setDeviceBypassed',
  'setDeviceParameter',
  'setPluginPreset',
  'removeTrack',
  'duplicateTrack',
  'reorderTrack',
  'addMarker',
  'updateMarker',
  'removeMarker',
  'addMidiNote',
  'insertMidiNotes',
  'updateMidiNote',
  'updateMidiNotes',
  'removeMidiNote',
  'removeMidiNotes',
  'quantizeMidiNotes',
  'transformMidiNotes',
  'duplicateMidiNotes',
  'setAudioClipTakeVariant',
  'activateTake',
  'placeTakeAsSeparateClip',
  'updateArrangementTimebase',
  'updateTimelineLoopRange',
  'updateTimelinePunchRange',
]);

const audioMethodNames = new Set<keyof NativeApi>([
  'previewAsset',
  'recoverAudioDevice',
  'retryStartupRuntime',
  'setAudioDriver',
  'enableMidiListening',
  'disableMidiListening',
  'startArrangeRecording',
  'recordAnotherTake',
  'startTakeComparison',
  'switchTakeComparisonVariant',
  'stopTakeComparison',
]);

const audioStatusCommandNames = new Set<keyof NativeApi>([
  'recoverAudioDevice',
  'retryStartupRuntime',
  'setAudioDriver',
  'setEmergencyMute',
  'resetFeedbackProtection',
  'resetOutputOverload',
  'previewAsset',
  'stopPreview',
  'previewInstrument',
  'stopInstrumentPreview',
  'openPluginAudition',
  'enableMidiListening',
  'disableMidiListening',
  'startArrangeRecording',
  'recordAnotherTake',
  'stopArrangeRecording',
  'startTakeComparison',
  'switchTakeComparisonVariant',
  'stopTakeComparison',
]);

const voidMethodNames = new Set<keyof NativeApi>([
  'deleteRecording',
  'installAppUpdate',
  'previewMasterGainDb',
  'previewAutomationValue',
  'previewSendLevel',
  'previewSidechainSendLevel',
  'previewChannelMix',
  'previewDeviceParameter',
  'previewNativeEffectParams',
  'openPluginEditor',
  'playTimeline',
  'pauseTimeline',
  'stopTimeline',
  'goToStartTimeline',
  'seekTimeline',
]);

function mergeBootstrap(overrides: Partial<BootstrapState> = {}): BootstrapState {
  const canonical = overrides.canonical ?? {
    projectId: overrides.projectState?.activeProjectId ?? '01900000-0000-7000-8000-000000000001',
    session: defaultSession(),
    work: defaultWork(),
    sequence: 0,
    history: defaultHistory(),
  };
  return {
    pluginCatalog: [],
    projectState: {
      activeProjectId: '01900000-0000-7000-8000-000000000001',
      projects: [
        {
          projectId: '01900000-0000-7000-8000-000000000001',
          name: 'Untitled Project',
          updatedAtMs: Date.now(),
          error: null,
        },
      ],
    },
    runtimeStarted: true,
    runtimeStartupFinished: true,
    recovered: false,
    safeMode: false,
    nativeAvailable: true,
    dataRoot: 'C:\\Riffra',
    vst3Root: 'C:\\Program Files\\Common Files\\VST3',
    scoreSync: { state: 'unlinked', projectId: canonical.projectId },
    hostConnection: {
      mode: 'attached',
      generation: 1,
      dataRoot: 'C:\\Riffra',
      instanceId: 'fake-desktop-host',
      pid: 1,
      reason: null,
    },
    ...overrides,
    canonical,
  };
}

function defaultInstrumentLibraryItems(): InstrumentLibraryItem[] {
  return [
    {
      id: 'builtin:01-clean-sub-bass',
      presetId: '01-clean-sub-bass',
      origin: 'builtIn',
      name: 'Clean Sub Bass',
      author: 'Riffra',
      description: 'A focused low-frequency bass instrument.',
      defaultCategory: 'Bass',
      category: 'Bass',
      defaultTags: ['bass', 'sub'],
      userTags: [],
      tags: ['bass', 'sub'],
      favorite: false,
      collectionIds: [],
      recommendedRange: { minMidi: 28, maxMidi: 72 },
      preview: {
        tempoBpm: 110,
        ticksPerBeat: 480,
        timeSignature: { numerator: 4, denominator: 4 },
        lengthTicks: 1920,
        notes: [{ tick: 0, durationTicks: 960, note: 36, velocity: 100 }],
      },
    },
    {
      id: 'builtin:02-warm-poly-pad',
      presetId: '02-warm-poly-pad',
      origin: 'builtIn',
      name: 'Warm Poly Pad',
      author: 'Riffra',
      description: 'A soft sustained pad for harmonic beds.',
      defaultCategory: 'Keys',
      category: 'Keys',
      defaultTags: ['pad', 'polyphonic'],
      userTags: [],
      tags: ['pad', 'polyphonic'],
      favorite: false,
      collectionIds: [],
      recommendedRange: { minMidi: 36, maxMidi: 96 },
      preview: {
        tempoBpm: 90,
        ticksPerBeat: 480,
        timeSignature: { numerator: 4, denominator: 4 },
        lengthTicks: 1920,
        notes: [{ tick: 0, durationTicks: 1440, note: 60, velocity: 88 }],
      },
    },
    {
      id: 'builtin:03-tight-drums',
      presetId: '03-tight-drums',
      origin: 'builtIn',
      name: 'Tight Drums',
      author: 'Riffra',
      description: 'A compact kit for rhythmic sketches.',
      defaultCategory: 'Drum',
      category: 'Drum',
      defaultTags: ['drums', 'kit'],
      userTags: [],
      tags: ['drums', 'kit'],
      favorite: false,
      collectionIds: [],
      recommendedRange: { minMidi: 36, maxMidi: 84 },
      preview: {
        tempoBpm: 120,
        ticksPerBeat: 480,
        timeSignature: { numerator: 4, denominator: 4 },
        lengthTicks: 1920,
        notes: [{ tick: 0, durationTicks: 120, note: 36, velocity: 110 }],
      },
    },
    {
      id: 'user:01900000-0000-7000-8000-000000000004',
      presetId: null,
      origin: 'user',
      name: 'Glass Current',
      author: 'Composer',
      description: 'A bright user instrument for melodic sketches.',
      defaultCategory: 'Keys',
      category: 'Keys',
      defaultTags: ['glass', 'bright'],
      userTags: [],
      tags: ['glass', 'bright'],
      favorite: false,
      collectionIds: [],
      recommendedRange: { minMidi: 48, maxMidi: 84 },
      preview: {
        tempoBpm: 100,
        ticksPerBeat: 480,
        timeSignature: { numerator: 4, denominator: 4 },
        lengthTicks: 1920,
        notes: [{ tick: 0, durationTicks: 480, note: 60, velocity: 96 }],
      },
    },
    {
      id: 'user:01900000-0000-7000-8000-000000000005',
      presetId: null,
      origin: 'user',
      name: 'Haze Chord',
      author: null,
      description: 'A user instrument without a preview definition.',
      defaultCategory: 'Other',
      category: 'Other',
      defaultTags: [],
      userTags: [],
      tags: [],
      favorite: false,
      collectionIds: [],
      recommendedRange: null,
      preview: null,
    },
  ];
}
