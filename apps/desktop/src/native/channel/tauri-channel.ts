import { invoke as tauriInvoke } from '@tauri-apps/api/core';
import { listen as tauriListen } from '@tauri-apps/api/event';
import type {
  AssetId,
  BootstrapState,
  HostConnectionBootstrap,
  HostConnectionState,
} from '@/model/generated';
import { HostConnectionChangedError, NativeCommandError } from '@/native/invoke';
import type { UpdaterApi } from '@/native/api/updater';
import type { HostChannel } from './host-channel';

/** Invokes a Desktop shell command and turns failures into structured errors. */
async function invokeTauri<T>(command: string, args: Record<string, unknown> = {}): Promise<T> {
  try {
    return await tauriInvoke<T>(command, args);
  } catch (error) {
    if (error instanceof HostConnectionChangedError || error instanceof NativeCommandError) {
      throw error;
    }
    throw new NativeCommandError(error);
  }
}

export const tauriHostChannel: HostChannel = {
  atComputer: true,
  output: null,
  dispatch: (command) =>
    invokeTauri('dispatch_control', { command: command.command, params: command.params }),
  bootstrap: () => invokeTauri<BootstrapState>('get_bootstrap_state'),
  connectionState: () => invokeTauri<HostConnectionState>('get_host_connection_state'),
  reconnect: () => invokeTauri<HostConnectionBootstrap>('reconnect_host'),
  importMidiBytes: (name, bytes) => invokeTauri<AssetId>('import_midi_bytes', { name, bytes }),
  listen<T>(event: string, callback: (payload: T) => void) {
    return tauriListen<T>(event, ({ payload }) => callback(payload));
  },
};

export const tauriUpdaterApi: UpdaterApi = {
  checkForAppUpdate: () => invokeTauri<string | null>('check_for_app_update'),
  installAppUpdate: async () => {
    await invokeTauri('install_app_update');
  },
};
