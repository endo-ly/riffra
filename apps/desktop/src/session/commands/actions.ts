import { isAudioEngineUsable, isEmergencyMuteActive } from '@/model/audio-status';
import { reconcileAudioSettings } from '@/model/audio-settings';
import type {
  AudioDriverConfig,
  BrowserAccessState,
  DeviceId,
  InstrumentLibraryItem,
  InternalEffectType,
  InternalParamValue,
  MissingDependency,
  PluginEntry,
  RecordingAsset,
  RecordingSessionId,
  RigState,
  ScanReport,
  TickRange,
} from '@/model/generated';
import { UNREFLECTED_ROW_ID } from '@/model/revision-rows';
import { tickToMusicalPosition } from '@/model/time-format';
import { ticksPerBar } from '@/model/timebase';
import { logNativeError } from '@/native/invoke';
import type { EffectAddSource } from '@/native/api/devices';
import type {
  HostConnectionBootstrap,
  HostConnectionChangedEvent,
} from '@/native/api/host-connection';
import type { NativeApi } from '@/native/native-api';
import { errorText } from '@/shared/errors';
import { notify } from '@/shared/notify';
import { selectBoot, selectCanonical, selectStartupRestoreReady } from '../mirror/selectors';
import type { HostScope } from '../mirror/types';
import type { QueryCache, QueryDefinition } from '../query/cache';
import {
  audioDeviceProbeQuery,
  catalogInstrumentsQuery,
  catalogPluginsQuery,
  historyListQuery,
  missingDependenciesQuery,
  recordingsQuery,
} from '../query/keys';
import type { SessionStore } from '../store';
import {
  createWorkspaceActions,
  selectHistoryRow,
  toggleHistoryRun,
  withHistoryUi,
} from '../view/actions';
import type { SessionCommit } from './commit';
import { createJobRunner } from './jobs';
import { createListening } from './listening';
import { createProjectActions } from './project';
import { createTransportActions } from './transport';

/**
 * Every command the UI can send. The object is stable for the session, and
 * results reach the mirror through Host events rather than command responses.
 */
export function createSessionActions(
  api: NativeApi,
  store: SessionStore,
  queries: QueryCache,
  commit: SessionCommit,
) {
  const mirror = () => store.getState().mirror;
  const sameHost = (hostScope: HostScope) => mirror().hostScope === hostScope;
  /** Reports a failure only while the Host that was asked is still connected. */
  const reporter = () => {
    const { hostScope } = mirror();
    return (title: string, cause: unknown) => {
      if (sameHost(hostScope)) notify.error(title, { cause });
    };
  };
  const invalidate = <T>(definition: QueryDefinition<T>) =>
    queries.invalidate(mirror(), definition);

  const jobs = createJobRunner(api, store);
  const listening = createListening(api, store);
  const transport = createTransportActions(api, store, listening);
  const project = createProjectActions(api, store, commit);

  /** Turns the loop on or off; the first four bars are looped when no range is set. */
  const toggleLoop = async () => {
    const canonical = selectCanonical(mirror());
    if (!canonical) return;
    const { timebase } = canonical.session.arrangement;
    const { enabled, startTick, endTick } = canonical.work.loopRange;
    await commit(
      api.updateTimelineLoopRange(
        !enabled,
        tickToMusicalPosition(startTick, timebase),
        tickToMusicalPosition(endTick > startTick ? endTick : ticksPerBar(timebase) * 4, timebase),
      ),
    );
  };

  const reloadRecordings = () => queries.fetch(mirror(), recordingsQuery(api));
  const recordingCommand = async (command: () => Promise<void>) => {
    if (mirror().recordingCommandPending) return false;
    const { hostScope } = mirror();
    const pending = (value: boolean) =>
      store.dispatchHostEvent({ type: 'recordingCommandPendingChanged', pending: value });
    pending(true);
    try {
      await command();
      return sameHost(hostScope);
    } catch (error) {
      if (sameHost(hostScope)) notify.error('Recording failed', { cause: error });
      return false;
    } finally {
      if (sameHost(hostScope)) pending(false);
    }
  };
  const startRecording = async (recordingSessionId?: RecordingSessionId) => {
    if (mirror().recordingStopPending) return false;
    const succeeded = await recordingCommand(async () => {
      await (recordingSessionId
        ? api.recordAnotherTake(recordingSessionId)
        : api.startArrangeRecording());
    });
    if (succeeded) invalidate(recordingsQuery(api));
    return succeeded;
  };
  const recording = {
    reload: reloadRecordings,
    start: startRecording,
    async toggle() {
      const { audioStatus, recordingStopPending } = mirror();
      if (audioStatus.recording.processing || recordingStopPending) return;
      if (!audioStatus.recording.active) {
        await startRecording();
        return;
      }
      const { hostScope } = mirror();
      const succeeded = await recordingCommand(async () => {
        const result = await api.stopArrangeRecording();
        if (!sameHost(hostScope)) return;
        store.dispatchHostEvent({ type: 'recordingStopAccepted', status: result.audio });
        await commit(Promise.resolve(result));
        if (result.finalization.state === 'recoveryRequired')
          notify.error('Recording could not be finalized', {
            message: 'The recorded files were kept in the Inbox.',
            cause: result.finalization.message,
          });
      });
      if (succeeded) invalidate(recordingsQuery(api));
    },
  };

  const reloadInstruments = () => invalidate(catalogInstrumentsQuery(api));
  const editInstrument = async (operation: () => Promise<InstrumentLibraryItem>) => {
    const fail = reporter();
    try {
      const item = await operation();
      queries.update(mirror(), catalogInstrumentsQuery(api), (catalog) => ({
        ...catalog,
        items: catalog.items.map((old) => (old.id === item.id ? item : old)),
      }));
    } catch (error) {
      fail('Instrument could not be updated', error);
    }
  };
  const editCollections = async <T>(failure: string, operation: () => Promise<T>) => {
    const fail = reporter();
    try {
      const result = await operation();
      reloadInstruments();
      return result;
    } catch (error) {
      fail(failure, error);
      return null;
    }
  };
  const editPlugin = async (operation: () => Promise<PluginEntry>) => {
    const fail = reporter();
    try {
      const plugin = await operation();
      invalidate(catalogPluginsQuery(api));
      return plugin;
    } catch (error) {
      fail('Plug-in option could not be updated', error);
      return null;
    }
  };
  const scanPlugins = () =>
    jobs.run(
      () => api.startScanJob(selectBoot(mirror())?.vst3Root),
      (report: ScanReport) => {
        invalidate(catalogPluginsQuery(api));
        reloadInstruments();
        notify.success(
          `Found ${report.plugins.length} plug-in${report.plugins.length === 1 ? '' : 's'}`,
          report.issues.length
            ? { message: `${report.issues.length} issue${report.issues.length === 1 ? '' : 's'}` }
            : {},
        );
      },
      (message) => notify.error('Plug-in scan failed', { cause: message }),
    );
  const catalog = {
    reloadInstruments,
    toggleFavorite: (item: InstrumentLibraryItem) =>
      editInstrument(() => api.setInstrumentFavorite(item.id, !item.favorite)),
    setCategory: (item: InstrumentLibraryItem, category: string | null) =>
      editInstrument(() => api.setInstrumentCategoryOverride(item.id, category)),
    setTags: (item: InstrumentLibraryItem, tags: string[]) =>
      editInstrument(() => api.setInstrumentUserTags(item.id, tags)),
    setCollectionMembership: (item: InstrumentLibraryItem, id: number, member: boolean) =>
      editInstrument(() => api.setInstrumentCollectionMembership(id, item.id, member)),
    createCollection: (name: string) =>
      editCollections('Collection could not be created', () =>
        api.createInstrumentCollection(name),
      ),
    async renameCollection(id: number, name: string) {
      await editCollections('Collection could not be renamed', () =>
        api.renameInstrumentCollection(id, name),
      );
    },
    async deleteCollection(id: number) {
      await editCollections('Collection could not be deleted', () =>
        api.deleteInstrumentCollection(id),
      );
    },
    setPluginRealtimeWarmUp: (pluginId: string, warmUpSeconds: number | null) =>
      editPlugin(() => api.setPluginRealtimeWarmUp(pluginId, warmUpSeconds)),
    setPluginOwnScore: (pluginId: string, playsOwnScore: boolean) =>
      editPlugin(() => api.setPluginOwnScore(pluginId, playsOwnScore)),
    scanPlugins,
    async openPluginAudition(plugin: PluginEntry) {
      const fail = reporter();
      try {
        await api.openPluginAudition(plugin.path);
      } catch (error) {
        fail('Plug-in could not open', error);
      }
    },
  };

  const missingQuery = () => {
    const key = mirror().readModel?.dependencyKey;
    return key === undefined ? null : missingDependenciesQuery(api, key);
  };
  const reloadMissing = () => {
    const definition = missingQuery();
    if (definition) invalidate(definition);
  };
  const removeMissing = (removed: (item: MissingDependency) => boolean) => {
    const definition = missingQuery();
    if (definition)
      queries.update(mirror(), definition, (items) => items.filter((item) => !removed(item)));
  };
  const missing = {
    reload: reloadMissing,
    async relink(item: MissingDependency, newPath: string) {
      if (item.assetId && (await commit(api.relinkMissingDependency(item.assetId, newPath))))
        reloadMissing();
    },
    async disablePlugin(deviceId: DeviceId) {
      if (await commit(api.disableMissingPlugin(deviceId))) reloadMissing();
    },
    async replacePlugin(deviceId: DeviceId, newPath: string) {
      if (await commit(api.replaceMissingTrackPlugin(deviceId, newPath))) reloadMissing();
    },
    async rescanPlugins() {
      try {
        if (await scanPlugins()) {
          await api.retryRuntimeProjection();
          reloadMissing();
        }
      } catch (error) {
        notify.error('Plug-in rescan failed', { cause: error });
      }
    },
    ignore(item: MissingDependency) {
      removeMissing((candidate) => candidate.kind === item.kind && candidate.id === item.id);
    },
    /** Drops the files of a recording that moved out of its directory. */
    clearRelocated(relocated: RecordingAsset) {
      const directory = relocated.path.replace(/[\\/]+$/, '').toLocaleLowerCase();
      removeMissing((item) => {
        const path = item.path.toLocaleLowerCase();
        return (
          path === directory ||
          (path.startsWith(directory) && /^[\\/]/.test(path.slice(directory.length)))
        );
      });
    },
  };

  // Rig state arrives with the initial load and with `rig-state-changed`, so a
  // command result only reports success and never overwrites a newer event.
  const rigCommand = async <T>(failure: string, operation: () => Promise<T>) => {
    try {
      return await operation();
    } catch (cause) {
      notify.error(failure, { cause });
      return null;
    }
  };
  /** The rig the result lists that the state before the command did not. */
  const addedRig = async (failure: string, operation: () => Promise<RigState>) => {
    const before = new Set(mirror().rigState.rigs.map((rig) => rig.id));
    const state = await rigCommand(failure, operation);
    return state?.rigs.find((rig) => !before.has(rig.id))?.id ?? null;
  };
  const rig = {
    async load() {
      const { hostScope } = mirror();
      const state = await rigCommand('Rigs could not be loaded', () => api.getRigState());
      if (state && sameHost(hostScope)) store.dispatchHostEvent({ type: 'rigStateChanged', state });
    },
    /** Creates a rig and resolves to its id, or `null` when the Host refused it. */
    create: (name: string, channelIndex: number) =>
      addedRig('Rig creation failed', () => api.createRig(name, channelIndex)),
    /** Resolves to whether the Host saved the patch. */
    update: async (
      rigId: string,
      patch: { name?: string; channelIndex?: number; gainDb?: number },
    ) => (await rigCommand('Rig could not be saved', () => api.updateRig(rigId, patch))) !== null,
    /** Duplicates a rig and resolves to the copy's id, or `null` when the Host refused it. */
    duplicate: (rigId: string) => addedRig('Rig duplication failed', () => api.duplicateRig(rigId)),
    async remove(rigId: string) {
      await rigCommand('Rig deletion failed', () => api.deleteRig(rigId));
    },
    async addEffect(rigId: string, source: EffectAddSource) {
      await rigCommand('Effect could not be added', () => api.addRigEffect(rigId, source));
    },
    async removeEffect(rigId: string, deviceId: DeviceId) {
      await rigCommand('Effect could not be removed', () => api.removeRigEffect(rigId, deviceId));
    },
    async moveEffect(rigId: string, orderedDeviceIds: DeviceId[]) {
      await rigCommand('Effects could not be reordered', () =>
        api.moveRigEffect(rigId, orderedDeviceIds),
      );
    },
    async setEffectBypassed(rigId: string, deviceId: DeviceId, bypassed: boolean) {
      await rigCommand('Bypass could not be changed', () =>
        api.setRigEffectBypassed(rigId, deviceId, bypassed),
      );
    },
    /** Saves native effect parameters; rejects when the Host refuses the edit. */
    async setNativeEffectParams(
      rigId: string,
      deviceId: DeviceId,
      params: Record<string, InternalParamValue>,
      effectType?: InternalEffectType,
    ) {
      await api.setRigNativeEffectParams(rigId, deviceId, params, effectType);
    },
    async start(rigId: string) {
      await rigCommand('Rig could not start', () => api.startRig(rigId));
    },
    async stop() {
      await rigCommand('Rig could not stop', () => api.stopRig());
    },
    async openEditor(rigId: string, deviceId: DeviceId) {
      await rigCommand('Plug-in editor could not open', () => api.openRigEditor(rigId, deviceId));
    },
  };

  const selectRow = (rowId: string) =>
    store.updateView((view) => withHistoryUi(view, selectHistoryRow(view.historyUi, rowId)));
  /** Runs a command of the active Project and reports it only while that Project is open. */
  const projectCommand = async (failure: string, operation: () => Promise<unknown>) => {
    const { projectScope } = mirror();
    try {
      await operation();
    } catch (cause) {
      if (mirror().projectScope === projectScope) notify.error(failure, { cause });
    }
  };
  const history = {
    selectRow,
    /** Selects the changes in the head that the linked Score file does not have. */
    selectUnreflected: () => selectRow(UNREFLECTED_ROW_ID),
    toggleRun(runKey: string) {
      const canonical = selectCanonical(mirror());
      if (!canonical) return;
      const { data: list } = queries.state(
        mirror(),
        historyListQuery(api, store.updateView, canonical.history.head.number),
      );
      if (!list) return;
      store.updateView((view) =>
        withHistoryUi(
          view,
          toggleHistoryRun(view.historyUi, list, canonical.history.unreflected, runKey),
        ),
      );
    },
    selectGroup(selectedGroupIndex: number | null) {
      store.updateView((view) => withHistoryUi(view, { ...view.historyUi, selectedGroupIndex }));
    },
    /** Auditions a revision's range; a rejected start is reported as a toast. */
    startAudition: (revision: number, range: TickRange) =>
      projectCommand('Audition failed', () =>
        listening.withListening(() => api.startAudition({ revision, range })),
      ),
    /** Ends the audition and returns playback to the head revision. */
    stopAudition: () => projectCommand('Could not stop the audition', () => api.stopAudition()),
    /** Loops a range and plays it from its start. */
    playRange: (range: TickRange) =>
      projectCommand('Playback could not start', () =>
        listening.withListening(async () => {
          if (mirror().audition.state !== 'idle') await history.stopAudition();
          const canonical = selectCanonical(mirror());
          if (!canonical) return;
          const timebase = canonical.session.arrangement.timebase;
          const start = tickToMusicalPosition(range.startTick, timebase);
          const end = tickToMusicalPosition(range.endTick, timebase);
          const updated = await commit(api.updateTimelineLoopRange(true, start, end));
          if (!updated) return;
          await transport.seek(range.startTick);
          await transport.play();
        }),
      ),
    async restore(revision: number) {
      if (mirror().historyRestoring) return false;
      const { projectScope } = mirror();
      const restoring = (value: boolean) =>
        store.dispatchHostEvent({ type: 'historyRestoringChanged', restoring: value });
      restoring(true);
      try {
        const result = await commit(api.restoreHistory(revision));
        if (!result || mirror().projectScope !== projectScope) return false;
        store.updateView((view) =>
          withHistoryUi(view, {
            ...view.historyUi,
            selectedRowId: null,
            selectedGroupIndex: null,
          }),
        );
        return true;
      } finally {
        if (mirror().projectScope === projectScope) restoring(false);
      }
    },
  };

  const audio = {
    /** Reads the device list, rescanning the drivers when `refresh` is set. */
    refreshDevices: (refresh: boolean) =>
      queries.fetch(mirror(), audioDeviceProbeQuery(api, refresh)),
    probeChannels: (driver: string, inputDevice: string, outputDevice: string) =>
      api.probeDeviceChannels(driver, inputDevice, outputDevice),
    recover: () => api.recoverAudioDevice(),
    retryStartup: () => api.retryStartupRuntime(),
    async selectDriver(config: AudioDriverConfig) {
      const { hostScope } = mirror();
      const status = await api.setAudioDriver(config);
      if (sameHost(hostScope) && isAudioEngineUsable(status)) {
        const effective = reconcileAudioSettings(
          {
            driver: config.driver,
            sampleRate: config.sampleRate ?? status.sampleRate ?? 48000,
            bufferSize: config.bufferSize ?? status.bufferSize ?? 256,
          },
          status,
        );
        if (effective.message)
          notify.info('Audio settings adjusted', { message: effective.message });
      }
      return status;
    },
    async enableMidi() {
      await api.enableMidiListening();
    },
    async toggleMute() {
      const fail = reporter();
      try {
        await api.setEmergencyMute(!isEmergencyMuteActive(mirror().audioStatus));
      } catch (error) {
        fail('Mute failed', error);
      }
    },
    async resetFeedback() {
      const fail = reporter();
      try {
        await api.resetFeedbackProtection();
      } catch (error) {
        fail('Feedback reset failed', error);
      }
    },
    async resetOutputOverload() {
      const fail = reporter();
      try {
        await api.resetOutputOverload();
      } catch (error) {
        fail('Overload reset failed', error);
      }
    },
  };

  let refreshSerial = 0;
  let reconnectSerial = 0;
  const hostError = (error: string | null) =>
    store.dispatchHostEvent({ type: 'hostErrorChanged', error });
  const reconnecting = (value: boolean) =>
    store.dispatchHostEvent({ type: 'hostReconnectingChanged', reconnecting: value });
  const host = {
    acceptEvent({ state, bootstrap }: HostConnectionChangedEvent) {
      store.dispatchHostEvent({
        type: 'hostConnectionChanged',
        state,
        bootstrap: bootstrap ?? null,
        error: state.mode === 'disconnected' ? state.reason : null,
      });
    },
    reportError: hostError,
    async refresh() {
      const serial = ++refreshSerial;
      try {
        const state = await api.getHostConnectionState();
        if (serial === refreshSerial)
          store.dispatchHostEvent({
            type: 'hostConnectionChanged',
            state,
            bootstrap: null,
            error: null,
          });
        return state;
      } catch (error) {
        if (serial === refreshSerial) hostError(errorText(error));
        return null;
      }
    },
    async reconnect(): Promise<HostConnectionBootstrap | null> {
      const serial = ++reconnectSerial;
      ++refreshSerial;
      reconnecting(true);
      try {
        const result = await api.reconnectHost();
        if (serial === reconnectSerial)
          store.dispatchHostEvent({
            type: 'hostConnectionChanged',
            state: result.state,
            bootstrap: result.bootstrap,
            error: null,
          });
        return result;
      } catch (error) {
        if (serial === reconnectSerial) hostError(errorText(error));
        return null;
      } finally {
        if (serial === reconnectSerial) reconnecting(false);
      }
    },
  };

  const updateApp = (patch: Partial<ReturnType<typeof mirror>['appUpdate']>) =>
    store.dispatchHostEvent({ type: 'appUpdateChanged', patch });
  // The startup check is silent because being offline is a normal operating
  // condition; the manual check reports failures instead of "up to date".
  const appUpdate = {
    async checkOnStartup() {
      if (!api.atComputer) return;
      try {
        updateApp({ availableVersion: await api.checkForAppUpdate() });
      } catch (error) {
        logNativeError('checkForAppUpdate')(error);
      }
    },
    async checkNow() {
      try {
        const version = await api.checkForAppUpdate();
        updateApp({ availableVersion: version, postponed: false });
        if (!version) notify.info('Riffra is up to date');
      } catch (error) {
        notify.error('Update check failed', { message: 'Try again later.', cause: error });
      }
    },
    async install() {
      const { availableVersion, installing } = mirror().appUpdate;
      if (!availableVersion || installing) return;
      updateApp({ installing: true });
      try {
        // A successful install restarts Riffra, so only a failure leaves the
        // app running to report it.
        await api.installAppUpdate();
      } catch (error) {
        updateApp({ installing: false });
        notify.error('Update failed', { message: 'Try again later.', cause: error });
      }
    },
    postpone: () => updateApp({ postponed: true }),
  };

  const applyBrowserAccess = (state: BrowserAccessState) =>
    store.dispatchHostEvent({ type: 'browserAccessChanged', state });
  // Starting waits for this, so it never publishes on the port being replaced.
  let portChange: Promise<unknown> = Promise.resolve();
  const browserAccess = {
    apply: applyBrowserAccess,
    async load() {
      try {
        applyBrowserAccess(await api.getBrowserAccessState());
      } catch (error) {
        notify.error('Browser access could not be loaded', { cause: error });
      }
    },
    /** Resolves to whether the port was changed. */
    setPort(port: number) {
      const change = portChange.then(async () => {
        try {
          applyBrowserAccess(await api.setBrowserAccessPort(port));
          return true;
        } catch (error) {
          notify.error('Browser access port could not be changed', { cause: error });
          return false;
        }
      });
      portChange = change;
      return change;
    },
    async start() {
      await portChange;
      try {
        applyBrowserAccess(await api.startBrowserAccess());
      } catch (error) {
        notify.error('Browser access could not start', { cause: error });
      }
    },
    async stop() {
      try {
        applyBrowserAccess(await api.stopBrowserAccess());
      } catch (error) {
        notify.error('Browser access could not stop', { cause: error });
      }
    },
  };

  let restoredHost: HostScope | null = null;
  const runtime = {
    async retryProjection() {
      if (mirror().projectionRetrying) return;
      const { hostScope } = mirror();
      store.dispatchHostEvent({ type: 'projectionRetryStarted' });
      try {
        const status = await api.retryRuntimeProjection();
        if (sameHost(hostScope))
          store.dispatchHostEvent({ type: 'runtimeProjectionChanged', status });
      } catch (error) {
        logNativeError('retryRuntimeProjection')(error);
        if (sameHost(hostScope)) store.dispatchHostEvent({ type: 'projectionRetryFailed' });
      } finally {
        if (sameHost(hostScope)) store.dispatchHostEvent({ type: 'projectionRetryFinished' });
      }
    },
    /** Once per Host: scans plug-ins and retries a startup that failed without them. */
    async tryStartupRestore() {
      const { hostScope } = mirror();
      if (restoredHost === hostScope || !selectStartupRestoreReady(mirror())) return;
      restoredHost = hostScope;
      if (!(await scanPlugins()) || !sameHost(hostScope) || mirror().runtimeStarted) return;
      try {
        await api.retryStartupRuntime();
      } catch (error) {
        logNativeError('retryStartupRuntime')(error);
        if (sameHost(hostScope))
          notify.error('Audio preparation failed', {
            message: 'Audio could not be prepared after the plug-in scan.',
          });
      }
    },
  };

  return {
    project,
    listening,
    transport: { ...transport, toggleLoop },
    recording,
    catalog,
    missing,
    rig,
    history,
    audio,
    host,
    browserAccess,
    appUpdate,
    runtime,
    jobs,
    workspace: createWorkspaceActions(store.updateView, api.output),
  };
}

export type SessionActions = ReturnType<typeof createSessionActions>;
