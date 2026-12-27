import type {
  AssetId,
  BootstrapState,
  ControlCommand,
  HostConnectionBootstrap,
  HostConnectionState,
} from '@/model/generated';

/** One way of reaching a Host: through the Desktop shell, or through `riffra web`. */
export interface HostChannel {
  dispatch(command: ControlCommand): Promise<unknown>;
  bootstrap(): Promise<BootstrapState>;
  connectionState(): Promise<HostConnectionState>;
  reconnect(): Promise<HostConnectionBootstrap>;
  importMidiBytes(name: string, bytes: number[]): Promise<AssetId>;
  listen<T>(event: string, callback: (payload: T) => void): Promise<() => void>;
}
