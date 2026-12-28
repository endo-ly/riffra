import type { BrowserAccessState } from '@/model/generated';
import { NativeCommandError } from '@/native/invoke';

export interface BrowserAccessApi {
  getBrowserAccessState(): Promise<BrowserAccessState>;
  setBrowserAccessPort(port: number): Promise<BrowserAccessState>;
  startBrowserAccess(): Promise<BrowserAccessState>;
  stopBrowserAccess(): Promise<BrowserAccessState>;
  onBrowserAccessChanged(callback: (state: BrowserAccessState) => void): Promise<() => void>;
}

function unsupported(): never {
  throw new NativeCommandError({
    code: 'unsupported',
    message: 'Browser access is only available in the Desktop app.',
  });
}

export const unsupportedBrowserAccessApi: BrowserAccessApi = {
  getBrowserAccessState: async () => unsupported(),
  setBrowserAccessPort: async () => unsupported(),
  startBrowserAccess: async () => unsupported(),
  stopBrowserAccess: async () => unsupported(),
  onBrowserAccessChanged: async () => unsupported(),
};
