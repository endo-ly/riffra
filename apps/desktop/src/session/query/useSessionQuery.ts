import { useCallback, useEffect, useMemo, useRef, useSyncExternalStore } from 'react';
import type {
  AudioDeviceProbe,
  HistoryDiff,
  HistoryList,
  MissingDependency,
  PluginEntry,
  RecordingAsset,
} from '@/model/generated';
import { useMirror, useSessionContext } from '../session-context';
import { selectCanonical, selectHostReady } from '../mirror/selectors';
import { equalInputs, type QueryDefinition, type QueryRequest, type QueryState } from './cache';
import {
  audioDeviceProbeQuery,
  catalogInstrumentsQuery,
  catalogPluginsQuery,
  historyDiffQuery,
  historyListQuery,
  missingDependenciesQuery,
  recordingsQuery,
  type HistoryDiffTarget,
  type InstrumentCatalog,
} from './keys';

interface NamedQueryData {
  catalogInstruments: InstrumentCatalog;
  catalogPlugins: PluginEntry[];
  audioDeviceProbe: AudioDeviceProbe;
  missingDependencies: MissingDependency[];
  historyList: HistoryList;
  recordings: RecordingAsset[];
}

type NamedQuery = keyof NamedQueryData;

export interface SessionQueryOptions {
  /** Keeps showing the previous result while new inputs are read. */
  keepPrevious?: boolean;
  enabled?: boolean;
}

export interface SessionQueryResult<T> {
  readonly data: T | null;
  readonly error: string | null;
  readonly loading: boolean;
}

const EMPTY: QueryState<never> = { data: null, error: null, inputs: null };
const unsubscribed = () => () => undefined;

/**
 * Reads Host data on demand. A named query is read once per scope and again
 * when its inputs change or it is invalidated; a custom request belongs to the
 * Project scope and is read once per key and inputs.
 */
export function useSessionQuery<N extends NamedQuery>(
  target: N | null,
  options?: SessionQueryOptions,
): SessionQueryResult<NamedQueryData[N]>;
export function useSessionQuery(
  target: HistoryDiffTarget | null,
  options?: SessionQueryOptions,
): SessionQueryResult<HistoryDiff>;
export function useSessionQuery<T>(
  request: QueryRequest<T> | null,
  options?: SessionQueryOptions,
): SessionQueryResult<T>;
export function useSessionQuery(
  target: NamedQuery | HistoryDiffTarget | QueryRequest<unknown> | null,
  { keepPrevious = false, enabled = true }: SessionQueryOptions = {},
): SessionQueryResult<unknown> {
  const { api, store, queries } = useSessionContext();
  const name = typeof target === 'string' ? target : null;
  const request = typeof target === 'object' && target && 'load' in target ? target : null;
  const diff = typeof target === 'object' && target && 'name' in target ? target : null;
  const diffFrom = diff?.from;
  const diffTo = diff?.to;
  const diffFromNumber = diff?.fromNumber;
  const hostScope = useMirror((mirror) => mirror.hostScope);
  const projectScope = useMirror((mirror) => mirror.projectScope);
  const ready = useMirror(selectHostReady);
  const dependencyKey = useMirror((mirror) =>
    name === 'missingDependencies' ? mirror.readModel?.dependencyKey : undefined,
  );
  const headNumber = useMirror((mirror) =>
    name === 'historyList' ? selectCanonical(mirror)?.history.head.number : undefined,
  );

  const definition = useMemo((): QueryDefinition<unknown> | null => {
    if (request) return { ...request, scope: 'project' };
    if (diffFrom !== undefined && diffTo !== undefined && diffFromNumber !== undefined)
      return historyDiffQuery(api, { from: diffFrom, to: diffTo, fromNumber: diffFromNumber });
    switch (name) {
      case null:
        return null;
      case 'catalogInstruments':
        return catalogInstrumentsQuery(api);
      case 'catalogPlugins':
        return catalogPluginsQuery(api);
      case 'audioDeviceProbe':
        return audioDeviceProbeQuery(api);
      case 'missingDependencies':
        return dependencyKey === undefined ? null : missingDependenciesQuery(api, dependencyKey);
      case 'historyList':
        return headNumber === undefined
          ? null
          : historyListQuery(api, store.updateView, headNumber);
      case 'recordings':
        return recordingsQuery(api);
    }
  }, [api, store, request, name, diffFrom, diffTo, diffFromNumber, dependencyKey, headNumber]);
  const scopes = useMemo(() => ({ hostScope, projectScope }), [hostScope, projectScope]);

  const subscribe = useCallback(
    (listener: () => void) =>
      definition ? queries.subscribe(scopes, definition, listener) : unsubscribed(),
    [queries, scopes, definition],
  );
  const getState = () => (definition ? queries.state(scopes, definition) : EMPTY);
  const state = useSyncExternalStore(subscribe, getState, getState);
  const previousData = useRef<unknown>(null);

  useEffect(() => {
    if (!definition || !enabled || !ready) return;
    queries.ensure(scopes, definition);
  }, [queries, scopes, definition, enabled, ready]);

  const current = !!definition && !!state.inputs && equalInputs(state.inputs, definition.inputs);
  if (current) previousData.current = state.data;
  const retainsPrevious = keepPrevious && definition !== null && !current;
  return {
    data: current ? state.data : retainsPrevious ? previousData.current : null,
    error: current ? state.error : null,
    loading: definition !== null && enabled && ready && !current,
  };
}
