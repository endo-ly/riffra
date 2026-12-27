import { useEffect } from 'react';
import { shallow } from 'zustand/vanilla/shallow';
import { logNativeError } from '@/native/invoke';
import { bindHostInitialLoad } from './host-initial-load';
import { selectHostReady, selectStartupRestoreReady } from './mirror/selectors';
import type { HostScope } from './mirror/types';
import { audioDeviceProbeQuery, recordingsQuery } from './query/keys';
import { useSessionContext, type Session } from './session-context';

export function bindWorkstationStartup({ api, store, queries, actions }: Session): () => void {
  let rigLoaded: HostScope | null = null;
  const mirror = () => store.getState().mirror;

  const stopRigLoad = store.subscribe(
    ({ mirror: state }) =>
      [
        state.hostScope.hostGeneration,
        state.projectScope.projectId,
        state.projectScope.sessionId,
        selectHostReady(state),
      ] as const,
    ([, , , ready]) => {
      if (!ready) {
        rigLoaded = null;
        return;
      }
      const { hostScope } = mirror();
      if (rigLoaded !== hostScope) {
        rigLoaded = hostScope;
        void actions.rig.load();
      }
    },
    { equalityFn: shallow, fireImmediately: true },
  );
  const stopInitialLoad = bindHostInitialLoad(store, () => {
    queries.ensure(mirror(), recordingsQuery(api));
    if (!api.atComputer) return;
    queries.ensure(mirror(), audioDeviceProbeQuery(api));
    void actions.audio.enableMidi().catch(logNativeError('enableMidi'));
  });
  const stopRestore = api.atComputer
    ? store.subscribe(
        ({ mirror: state }) => selectStartupRestoreReady(state),
        (ready) => {
          if (ready) void actions.runtime.tryStartupRestore();
        },
        { fireImmediately: true },
      )
    : () => undefined;

  return () => {
    stopRigLoad();
    stopInitialLoad();
    stopRestore();
  };
}

/** Binds the Desktop-only workstation startup to the session for the app's lifetime. */
export function useWorkstationStartup() {
  const session = useSessionContext();
  useEffect(() => bindWorkstationStartup(session), [session]);
}
