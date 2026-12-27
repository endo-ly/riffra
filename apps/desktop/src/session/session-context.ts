import { createContext, useContext } from 'react';
import { useStore } from 'zustand';
import type { NativeApi } from '@/native/native-api';
import { AudioMetersStore } from './audio-meters';
import { createSessionActions, type SessionActions } from './commands/actions';
import { canonicalApplier, createSessionCommit, type SessionCommit } from './commands/commit';
import type { HostMirrorState } from './mirror/types';
import { PlaybackFrames } from './playback-frames';
import { QueryCache } from './query/cache';
import { createSessionStore, type SessionStore } from './store';
import type { ViewState } from './view/types';

/** Everything one mounted session owns. */
export interface Session {
  readonly api: NativeApi;
  readonly store: SessionStore;
  readonly meters: AudioMetersStore;
  readonly playbackFrames: PlaybackFrames;
  readonly queries: QueryCache;
  readonly commit: SessionCommit;
  readonly actions: SessionActions;
}

export function createSession(api: NativeApi): Session {
  const store = createSessionStore();
  const queries = new QueryCache();
  const commit = createSessionCommit(canonicalApplier(store));
  return {
    api,
    store,
    meters: new AudioMetersStore(),
    playbackFrames: new PlaybackFrames(),
    queries,
    commit,
    actions: createSessionActions(api, store, queries, commit),
  };
}

export const SessionContext = createContext<Session | null>(null);

export function useSessionContext(): Session {
  const session = useContext(SessionContext);
  if (!session) throw new Error('SessionProvider is required');
  return session;
}

/** Reads Host state; select single fields, or wrap the selector with `useShallow`. */
export function useMirror<T>(selector: (mirror: HostMirrorState) => T): T {
  return useStore(useSessionContext().store, (state) => selector(state.mirror));
}

/** Reads local UI state. */
export function useView<T>(selector: (view: ViewState) => T): T {
  return useStore(useSessionContext().store, (state) => selector(state.view));
}

/** The session's Host API, for domain calls that have no dedicated action. */
export function useSessionApi(): NativeApi {
  return useSessionContext().api;
}

/** Whether operations that need the computer itself are available on this client. */
export function useAtComputer(): boolean {
  return useSessionContext().api.atComputer;
}

/** A stable reader of the latest state, for event handlers and teardown. */
export function useSessionSnapshot(): () => {
  readonly mirror: HostMirrorState;
  readonly view: ViewState;
} {
  return useSessionContext().store.getState;
}

/** The commands of the session; the object never changes. */
export function useSessionActions(): SessionActions {
  return useSessionContext().actions;
}
