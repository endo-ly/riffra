import { useEffect, type ReactNode } from 'react';
import { bindSessionRuntime } from './runtime';
import { useSessionContext } from './session-context';

/** Binds the Native events and timers of the session for its whole lifetime. */
export function useSessionRuntime() {
  const session = useSessionContext();
  useEffect(() => bindSessionRuntime(session), [session]);
}

/** Keeps the session connected above the screen that is shown. */
export function SessionRuntime({ children }: { children: ReactNode }) {
  useSessionRuntime();
  return <>{children}</>;
}
