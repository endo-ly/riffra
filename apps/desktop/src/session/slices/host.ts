import type { BootstrapState, HostConnectionState } from '@/model/generated';
import type {
  HostConnectionApi,
  HostConnectionBootstrap,
  HostConnectionChangedEvent,
} from '@/native/api/host-connection';
import { errorText } from '@/shared/errors';

export interface HostSlice {
  connection: HostConnectionState;
  reconnecting: boolean;
  error: string | null;
  bootstrapSupplied: boolean;
  refresh(): Promise<HostConnectionState | null>;
  reconnect(): Promise<HostConnectionBootstrap | null>;
  adoptConnection(state: HostConnectionState): void;
  acceptEvent(event: HostConnectionChangedEvent): void;
  setError(error: string): void;
}

export function createHostSlice(
  api: Pick<HostConnectionApi, 'getHostConnectionState' | 'reconnectHost'>,
  get: () => HostSlice,
  update: (patch: Partial<HostSlice>) => void,
  resetSession: () => void,
  acceptBootstrap: (state: BootstrapState) => void,
): HostSlice {
  let refreshSerial = 0;
  let reconnectSerial = 0;
  const adopt = (state: HostConnectionState) => {
    if (state.generation < get().connection.generation) return false;
    if (state.generation !== get().connection.generation) resetSession();
    update({ connection: state });
    return true;
  };
  const adoptConnection = (state: HostConnectionState) => {
    adopt(state);
  };
  return {
    connection: {
      mode: 'disconnected',
      generation: 0,
      dataRoot: null,
      instanceId: null,
      pid: null,
      reason: 'Host connection is being established',
    },
    reconnecting: false,
    error: null,
    bootstrapSupplied: false,
    adoptConnection,
    acceptEvent(event) {
      const state = event.state;
      if (event.bootstrap) update({ bootstrapSupplied: true });
      if (adopt(state) && event.bootstrap) acceptBootstrap(event.bootstrap);
      if (event.bootstrap) update({ bootstrapSupplied: false });
      update({ error: state.mode === 'disconnected' ? state.reason : null });
    },
    setError: (error) => update({ error }),
    async refresh() {
      const serial = ++refreshSerial;
      try {
        const next = await api.getHostConnectionState();
        if (serial !== refreshSerial) return next;
        adoptConnection(next);
        update({ error: null });
        return next;
      } catch (error) {
        if (serial === refreshSerial) update({ error: errorText(error) });
        return null;
      }
    },
    async reconnect() {
      const serial = ++reconnectSerial;
      ++refreshSerial;
      update({ reconnecting: true, error: null });
      try {
        const result = await api.reconnectHost();
        if (serial === reconnectSerial && adopt(result.state)) acceptBootstrap(result.bootstrap);
        return result;
      } catch (error) {
        if (serial === reconnectSerial) update({ error: errorText(error) });
        return null;
      } finally {
        if (serial === reconnectSerial) update({ reconnecting: false });
      }
    },
  };
}
