import type { BootstrapState, RuntimeStartupFinished } from '@/model/generated';
import { listen } from '@tauri-apps/api/event';
import type { HostBridge } from '@/native/invoke';

export interface BootstrapApi {
  bootstrap(): Promise<BootstrapState>;
  onRuntimeStartupFinished(callback: (event: RuntimeStartupFinished) => void): Promise<() => void>;
}

export function createBootstrapApi(bridge: HostBridge): BootstrapApi {
  return {
    async bootstrap() {
      const state = await bridge.invokeHost<BootstrapState>('get_bootstrap_state');
      bridge.adoptHostConnection(state.hostConnection);
      return state;
    },
    onRuntimeStartupFinished: (callback) =>
      listen<RuntimeStartupFinished>('runtime-startup-finished', ({ payload }) =>
        callback(payload),
      ),
  };
}
