import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import { createNativeApi } from '@/native/api/native-implementation';
import { WebHostChannel } from '@/native/channel/web-channel';
import { HostBridge } from '@/native/invoke';
import { SessionProvider } from '@/session';
import '@/styles/tokens.css';
import '@/styles/styles.css';
import { CompanionApp } from './CompanionApp';

const root = document.getElementById('root');
if (!root) throw new Error('Root element was not found.');
const channel = new WebHostChannel();
const api = createNativeApi(new HostBridge(channel));
createRoot(root).render(
  <StrictMode>
    <SessionProvider api={api}>
      <CompanionApp />
    </SessionProvider>
  </StrictMode>,
);
