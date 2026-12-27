import type {
  AssetId,
  BootstrapState,
  ControlCommand,
  HostConnectionBootstrap,
  HostConnectionState,
} from '@/model/generated';
import type { HostOutput } from '@/native/output/host-output';

/** One way of reaching a Host: through the Desktop shell, or through `riffra web`. */
export interface HostChannel {
  /** Whether operations that need the computer itself are available on this client. */
  readonly atComputer: boolean;
  /** The Host's sound played on this device, or `null` when the shell uses the local audio devices. */
  readonly output: HostOutput | null;
  dispatch(command: ControlCommand): Promise<unknown>;
  bootstrap(): Promise<BootstrapState>;
  connectionState(): Promise<HostConnectionState>;
  reconnect(): Promise<HostConnectionBootstrap>;
  importMidiBytes(name: string, bytes: number[]): Promise<AssetId>;
  listen<T>(event: string, callback: (payload: T) => void): Promise<() => void>;
}
