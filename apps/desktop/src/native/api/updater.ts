import { invokeTauri } from '@/native/channel/tauri-channel';

export interface UpdaterApi {
  checkForAppUpdate(): Promise<string | null>;
  installAppUpdate(): Promise<void>;
}

async function checkForAppUpdate(): Promise<string | null> {
  return invokeTauri<string | null>('check_for_app_update');
}

async function installAppUpdate(): Promise<void> {
  await invokeTauri('install_app_update');
}

export const updaterApi: UpdaterApi = {
  checkForAppUpdate,
  installAppUpdate,
};
