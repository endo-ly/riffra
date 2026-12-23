import type {
  HostConnectionBootstrap,
  HostConnectionChangedEvent,
  HostConnectionState,
} from '@/model/generated';
import { listen } from '@tauri-apps/api/event';
import { HostConnectionChangedError, invoke, type HostBridge } from '@/native/invoke';
export type { HostConnectionBootstrap, HostConnectionChangedEvent };

export interface HostConnectionApi {
  getHostConnectionState(): Promise<HostConnectionState>;
  reconnectHost(): Promise<HostConnectionBootstrap>;
  onHostConnectionChanged(
    callback: (event: HostConnectionChangedEvent) => void,
  ): Promise<() => void>;
}

export function createHostConnectionApi(bridge: HostBridge): HostConnectionApi {
  let connectionOperationSerial = 0;
  let stateRequestSerial = 0;
  return {
    async getHostConnectionState(): Promise<HostConnectionState> {
      const serial = ++stateRequestSerial;
      const state = await invoke<HostConnectionState>('get_host_connection_state');
      if (serial !== stateRequestSerial) throw new HostConnectionChangedError();
      bridge.adoptHostConnection(state);
      return state;
    },

    async reconnectHost(): Promise<HostConnectionBootstrap> {
      const serial = ++connectionOperationSerial;
      ++stateRequestSerial;
      let result: HostConnectionBootstrap;
      try {
        result = await invoke<HostConnectionBootstrap>('reconnect_host');
      } catch (error) {
        if (serial !== connectionOperationSerial) throw new HostConnectionChangedError();
        throw error;
      }
      if (serial !== connectionOperationSerial) throw new HostConnectionChangedError();
      bridge.adoptHostConnection(result.state);
      return result;
    },

    async onHostConnectionChanged(
      callback: (event: HostConnectionChangedEvent) => void,
    ): Promise<() => void> {
      return listen<HostConnectionChangedEvent>('host-connection-changed', ({ payload }) => {
        if (!bridge.adoptHostConnection(payload.state)) return;
        callback(payload);
      });
    },
  };
}
