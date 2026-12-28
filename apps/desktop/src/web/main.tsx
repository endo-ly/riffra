import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import { createNativeApi } from '@/native/api/native-implementation';
import { unsupportedBrowserAccessApi } from '@/native/api/browser-access';
import { browserUpdaterApi } from '@/native/api/updater';
import { WebHostChannel } from '@/native/channel/web-channel';
import { HostBridge } from '@/native/invoke';
import { SessionProvider, SessionRuntime } from '@/session';
import '@/styles/tokens.css';
import '@/styles/styles.css';
import { ScreenSwitch } from './ScreenSwitch';

const root = document.getElementById('root');
if (!root) throw new Error('Root element was not found.');
const api = createNativeApi(
  new HostBridge(new WebHostChannel()),
  browserUpdaterApi,
  unsupportedBrowserAccessApi,
);
createRoot(root).render(
  <StrictMode>
    <SessionProvider api={api}>
      <SessionRuntime>
        <ScreenSwitch />
      </SessionRuntime>
    </SessionProvider>
  </StrictMode>,
);
