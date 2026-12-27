import type { BootstrapState, RuntimeStartupFinished } from '@/model/generated';
import type { HostBridge } from '@/native/invoke';

export interface BootstrapApi {
  bootstrap(): Promise<BootstrapState>;
  onRuntimeStartupFinished(callback: (event: RuntimeStartupFinished) => void): Promise<() => void>;
}

export function createBootstrapApi(bridge: HostBridge): BootstrapApi {
  return {
    async bootstrap() {
      const state = await bridge.run((channel) => channel.bootstrap());
      bridge.adoptHostConnection(state.hostConnection);
      return state;
    },
    onRuntimeStartupFinished: (callback) =>
      bridge.listen<RuntimeStartupFinished>('runtime-startup-finished', callback),
  };
}
