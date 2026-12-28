import { canonicalState, defaultHistory, defaultProjectState, defaultSession } from './fixtures';
import { NativeCommandError } from '@/native/invoke';
import type { NativeApi } from '@/native/native-api';
import type { NativeEventApi } from '@/native/api/events';
import { nativeApiMethodNames } from './method-names';

const hostConnection = {
  mode: 'disconnected',
  generation: 1,
  dataRoot: null,
  instanceId: null,
  pid: null,
  reason: 'Native Host is unavailable in browser preview',
} as const;

type BrowserPreviewReads = Pick<
  NativeApi,
  | 'bootstrap'
  | 'atComputer'
  | 'output'
  | 'listHistory'
  | 'diffHistory'
  | 'getHostConnectionState'
  | 'onHostConnectionChanged'
  | 'getBrowserAccessState'
  | 'onBrowserAccessChanged'
  | 'onRuntimeStartupFinished'
  | 'checkForAppUpdate'
  | 'listInstruments'
  | 'listInstrumentCategories'
  | 'listInstrumentCollections'
  | 'listPlugins'
  | 'listRecordings'
  | 'getVisualSnapshot'
  | 'searchLibrary'
  | 'getMissingDependencies'
  | 'getRigState'
  | keyof NativeEventApi
>;

const noop = () => () => undefined;
const reads: BrowserPreviewReads = {
  bootstrap: async () => ({
    canonical: canonicalState(defaultSession()),
    projectState: defaultProjectState(),
    pluginCatalog: [],
    runtimeStarted: false,
    runtimeStartupFinished: false,
    recovered: false,
    safeMode: false,
    nativeAvailable: false,
    dataRoot: 'Browser preview — native persistence is unavailable',
    vst3Root: 'C:\\Program Files\\Common Files\\VST3',
    scoreSync: { state: 'unlinked', projectId: defaultProjectState().activeProjectId },
    hostConnection,
  }),
  atComputer: true,
  output: null,
  listHistory: async () => {
    const history = defaultHistory();
    return { entries: [history.head], head: history.head.number, scoreBase: history.scoreBase };
  },
  diffHistory: async () => {
    const history = defaultHistory();
    return {
      from: history.head,
      to: history.head,
      ppq: defaultSession().arrangement.timebase.ppq,
      changes: [],
      groups: [],
    };
  },
  getHostConnectionState: async () => hostConnection,
  onHostConnectionChanged: async () => () => undefined,
  getBrowserAccessState: async () => ({ revision: 0, port: 8447, access: { mode: 'off' } }),
  onBrowserAccessChanged: async () => () => undefined,
  onRuntimeStartupFinished: async () => () => undefined,
  checkForAppUpdate: async () => null,
  listInstruments: async () => [],
  listInstrumentCategories: async () => [],
  listInstrumentCollections: async () => [],
  listPlugins: async () => [],
  listRecordings: async () => [],
  getVisualSnapshot: async () => null,
  searchLibrary: async () => [],
  getMissingDependencies: async () => [],
  getRigState: async () => ({ rigs: [], activeRigId: null, lastPlayedRigId: null }),
  onAudioStatus: noop,
  onAudioMeters: noop,
  onAuditionStatusChanged: noop,
  onCanonicalStateChanged: noop,
  onProjectStateChanged: noop,
  onProjectActivated: noop,
  onTransportStatus: noop,
  onRuntimeProjectionStatus: noop,
  onRuntimeRestarted: noop,
  onRecordingFinalized: noop,
  onScoreSyncStatusChanged: noop,
  onRigStateChanged: noop,
  onJobStatusChanged: noop,
};

export function createBrowserPreviewApi(): NativeApi {
  const rejected = Object.fromEntries(
    nativeApiMethodNames.map((method) => [
      method,
      async () => {
        throw new NativeCommandError({
          code: 'browserPreview',
          message: `${method} requires the Desktop runtime`,
        });
      },
    ]),
  );
  return { ...rejected, ...reads } as NativeApi;
}
