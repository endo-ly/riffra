import { NativeCommandError } from '@/native/invoke';

export interface UpdaterApi {
  checkForAppUpdate(): Promise<string | null>;
  installAppUpdate(): Promise<void>;
}

function unsupported(): never {
  throw new NativeCommandError({
    code: 'unsupported',
    message: 'App updates are only available in the Desktop app.',
  });
}

export const browserUpdaterApi: UpdaterApi = {
  checkForAppUpdate: async () => unsupported(),
  installAppUpdate: async () => {
    unsupported();
  },
};
