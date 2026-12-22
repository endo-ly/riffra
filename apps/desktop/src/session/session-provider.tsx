import { useEffect, useState, type ReactNode } from 'react';
import type { NativeApi } from '@/native/native-api';
import { AudioMetersContext } from './audio-meters';
import { createSession, SessionContext, type Session } from './session-context';

/** Provides a session built by `createSession`. */
export function SessionScopeProvider({
  session,
  children,
}: {
  session: Session;
  children: ReactNode;
}) {
  return (
    <SessionContext.Provider value={session}>
      <AudioMetersContext.Provider value={session.meters}>{children}</AudioMetersContext.Provider>
    </SessionContext.Provider>
  );
}

export function SessionProvider({ api, children }: { api: NativeApi; children: ReactNode }) {
  const [session] = useState(() => createSession(api));
  useEffect(() => () => session.meters.dispose(), [session]);
  return <SessionScopeProvider session={session}>{children}</SessionScopeProvider>;
}
