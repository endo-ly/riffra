import { isNativeRuntime, HostBridge } from '@/native/invoke';
import { tauriHostChannel, tauriUpdaterApi } from '@/native/channel/tauri-channel';
import { createBrowserPreviewApi } from '@/native/preview/preview-api';
import { createNativeApi } from './native-implementation';

export const defaultNativeApi = isNativeRuntime()
  ? createNativeApi(new HostBridge(tauriHostChannel), tauriUpdaterApi)
  : createBrowserPreviewApi();
