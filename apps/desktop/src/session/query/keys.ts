import type {
  AudioDeviceProbe,
  HistoryDiff,
  HistoryList,
  InstrumentCollection,
  InstrumentLibraryItem,
  MissingDependency,
  PluginEntry,
  RecordingAsset,
  RevisionRef,
} from '@/model/generated';
import type { HistoryRow } from '@/model/revision-rows';
import { logNativeError } from '@/native/invoke';
import type { NativeApi } from '@/native/native-api';
import { notify } from '@/shared/notify';
import { selectCanonical } from '../mirror/selectors';
import { withHistoryUi, type UpdateView } from '../view/actions';
import { followHistoryList } from '../view/reconcile';
import type { QueryDefinition } from './cache';

export interface InstrumentCatalog {
  readonly items: InstrumentLibraryItem[];
  readonly categories: string[];
  readonly collections: InstrumentCollection[];
}

export interface HistoryDiffTarget {
  readonly name: 'historyDiff';
  readonly from: RevisionRef;
  readonly to: number;
  readonly fromNumber: number;
}

/** The diff a History row shows, or none for a row without a base revision. */
export function historyDiffTarget(row: HistoryRow | null): HistoryDiffTarget | null {
  if (!row || row.diff.from === null || row.diff.fromNumber === null) return null;
  const { from, to, fromNumber } = row.diff;
  return { name: 'historyDiff', from, to, fromNumber };
}

export function catalogInstrumentsQuery(api: NativeApi): QueryDefinition<InstrumentCatalog> {
  return {
    scope: 'host',
    key: 'catalogInstruments',
    inputs: [],
    load: async () => {
      const [items, categories, collections] = await Promise.all([
        api.listInstruments(),
        api.listInstrumentCategories(),
        api.listInstrumentCollections(),
      ]);
      return { items, categories, collections };
    },
    onError: (cause) => notify.error('Instruments could not load', { cause }),
  };
}

export function catalogPluginsQuery(api: NativeApi): QueryDefinition<PluginEntry[]> {
  return {
    scope: 'host',
    key: 'catalogPlugins',
    inputs: [],
    load: () => api.listPlugins(),
    onError: (cause) => notify.error('Plug-ins could not load', { cause }),
  };
}

export function audioDeviceProbeQuery(
  api: NativeApi,
  refresh = false,
): QueryDefinition<AudioDeviceProbe> {
  return {
    scope: 'host',
    key: 'audioDeviceProbe',
    inputs: [],
    load: () => api.probeAudioDevices(refresh),
    onError: logNativeError('probeAudioDevices'),
  };
}

export function missingDependenciesQuery(
  api: NativeApi,
  dependencyKey: string,
): QueryDefinition<MissingDependency[]> {
  return {
    scope: 'project',
    key: 'missingDependencies',
    inputs: [dependencyKey],
    load: () => api.getMissingDependencies(),
    onError: logNativeError('getMissingDependencies'),
  };
}

export function historyListQuery(
  api: NativeApi,
  updateView: UpdateView,
  headNumber: number,
): QueryDefinition<HistoryList> {
  return {
    scope: 'project',
    key: 'historyList',
    inputs: [headNumber],
    load: () => api.listHistory(),
    onLoaded: (previous, next) =>
      updateView((view, mirror) =>
        withHistoryUi(
          view,
          followHistoryList(
            view.historyUi,
            previous,
            next,
            selectCanonical(mirror)?.history.unreflected ?? false,
          ),
        ),
      ),
  };
}

export function historyDiffQuery(
  api: NativeApi,
  { from, to, fromNumber }: Omit<HistoryDiffTarget, 'name'>,
): QueryDefinition<HistoryDiff> {
  return {
    scope: 'project',
    key: `historyDiff:${fromNumber}:${to}`,
    inputs: [],
    load: () => api.diffHistory({ from, to }),
  };
}

export function recordingsQuery(api: NativeApi): QueryDefinition<RecordingAsset[]> {
  return {
    scope: 'project',
    key: 'recordings',
    inputs: [],
    load: () => api.listRecordings(),
    onError: logNativeError('listRecordings'),
  };
}
