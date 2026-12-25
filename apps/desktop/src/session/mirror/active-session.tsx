import { createContext, useCallback, useContext, useState, type ReactNode } from 'react';
import { useStore } from 'zustand';
import type { BootstrapState, ClientCanonicalState, CreativeSession } from '@/model/generated';
import type { SessionReadModel } from '@/model/session-read-model';
import { useMirror, useSessionContext } from '../session-context';
import type { HostMirrorState } from './types';

/** The bootstrapped Project session, available below `ActiveSessionBoundary`. */
export interface ActiveSession {
  readonly boot: BootstrapState;
  readonly canonical: ClientCanonicalState;
  readonly session: CreativeSession;
  readonly readModel: SessionReadModel;
}

type ReadActiveSession = (mirror: HostMirrorState) => ActiveSession;

const ActiveSessionContext = createContext<ReadActiveSession | null>(null);

/**
 * Keeps the snapshot identity while its parts are unchanged, and holds the last
 * one so that subscribers of a session being torn down never read nothing.
 */
function activeSessionReader(): ReadActiveSession {
  let last: ActiveSession | null = null;
  return ({ bootstrap, readModel }) => {
    if (
      bootstrap.kind === 'ready' &&
      readModel &&
      (last?.boot !== bootstrap.boot || last.readModel !== readModel)
    )
      last = {
        boot: bootstrap.boot,
        canonical: bootstrap.boot.canonical,
        session: bootstrap.boot.canonical.session,
        readModel,
      };
    if (!last) throw new Error('ActiveSessionBoundary rendered without a ready session');
    return last;
  };
}

/** Renders its children only once a session is ready. */
export function ActiveSessionBoundary({
  children,
  fallback = null,
}: {
  children: ReactNode;
  fallback?: ReactNode;
}) {
  const ready = useMirror((mirror) => mirror.bootstrap.kind === 'ready');
  const [read] = useState(activeSessionReader);
  if (!ready) return fallback;
  return <ActiveSessionContext.Provider value={read}>{children}</ActiveSessionContext.Provider>;
}

function useActiveSessionReader(): ReadActiveSession {
  const read = useContext(ActiveSessionContext);
  if (!read) throw new Error('ActiveSessionBoundary is required');
  return read;
}

export function useActiveSession(): ActiveSession;
export function useActiveSession<T>(selector: (active: ActiveSession) => T): T;
export function useActiveSession(selector?: (active: ActiveSession) => unknown): unknown {
  const read = useActiveSessionReader();
  const { store } = useSessionContext();
  return useStore(store, (state) => {
    const active = read(state.mirror);
    return selector ? selector(active) : active;
  });
}

/** A stable reader of the latest active session, for event handlers. */
export function useActiveSessionSnapshot(): () => ActiveSession {
  const read = useActiveSessionReader();
  const { store } = useSessionContext();
  return useCallback(() => read(store.getState().mirror), [read, store]);
}
