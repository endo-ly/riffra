import { useState, type ReactNode } from 'react';
import { render, type RenderOptions, type RenderResult } from '@testing-library/react';
import type {
  ClientCanonicalState,
  CreativeSession,
  HistoryState,
  TrackId,
  WorkState,
} from '@/model/generated';
import { canonicalState } from '@/native/preview/fixtures';
import { selectCanonical } from '@/session/mirror/selectors';
import { ActiveSessionBoundary } from '@/session/mirror/active-session';
import { createSession, type Session } from '@/session/session-context';
import { SessionScopeProvider } from '@/session/session-provider';
import { createFakeNativeApi, type FakeNativeApi } from './fake-native-api';

/** State a test starts from once the app has accepted its bootstrap. */
export interface TestSessionSeed {
  session?: CreativeSession;
  work?: WorkState;
  history?: HistoryState;
  focusedTrackId?: TrackId | null;
  /** Receives every canonical the mirror accepts, the way a view reads the Host. */
  applyCanonical?: (canonical: ClientCanonicalState) => void;
}

/** Builds a session that has already accepted a bootstrap, as a started app has. */
export function createTestSession(api: FakeNativeApi, seed: TestSessionSeed = {}): Session {
  const session = createSession(api);
  const { store } = session;
  store.dispatchHostEvent({
    type: 'hostConnectionChanged',
    state: api.hostConnectionState,
    bootstrap: null,
    error: null,
  });
  const canonical = canonicalState(
    seed.session ?? api.bootstrapState.canonical.session,
    seed.work ?? api.bootstrapState.canonical.work,
    seed.history ?? api.bootstrapState.canonical.history,
  );
  store.dispatchHostEvent({ type: 'bootstrapped', boot: { ...api.bootstrapState, canonical } });
  store.dispatchHostEvent({ type: 'audioStatusChanged', status: api.audio });
  if (seed.focusedTrackId !== undefined) session.actions.workspace.focusTrack(seed.focusedTrackId);
  const apply = seed.applyCanonical;
  if (apply)
    store.subscribe(
      ({ mirror }) => selectCanonical(mirror),
      (next) => {
        if (next) apply(next);
      },
    );
  return session;
}

export function TestSessionProvider({
  children,
  api,
  session,
}: {
  children: ReactNode;
  api: FakeNativeApi;
  session?: Session;
}) {
  const [provided] = useState(() => session ?? createTestSession(api));
  return (
    <SessionScopeProvider session={provided}>
      {/* A session without a bootstrap renders what the app shows outside the boundary. */}
      <ActiveSessionBoundary fallback={children}>{children}</ActiveSessionBoundary>
    </SessionScopeProvider>
  );
}

interface RenderWithSessionOptions extends Omit<RenderOptions, 'wrapper'> {
  api?: FakeNativeApi;
  session?: Session;
  seed?: TestSessionSeed;
}

/** Renders under a session and returns the session and the fake Native API. */
export function renderWithSession(
  ui: ReactNode,
  { api = createFakeNativeApi(), session, seed, ...options }: RenderWithSessionOptions = {},
): RenderResult & { api: FakeNativeApi; session: Session } {
  const provided = session ?? createTestSession(api, seed);
  const result = render(ui, {
    ...options,
    wrapper: ({ children }) => (
      <TestSessionProvider api={api} session={provided}>
        {children}
      </TestSessionProvider>
    ),
  });
  return { ...result, api, session: provided };
}
