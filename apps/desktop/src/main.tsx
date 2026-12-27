import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import App from '@/app/App';
import { defaultNativeApi } from '@/native/api';
import { SessionProvider, SessionRuntime } from '@/session';
import '@/styles/tokens.css';
import '@/styles/styles.css';

const root = document.getElementById('root');
if (!root) throw new Error('Root element was not found.');
createRoot(root).render(
  <StrictMode>
    <SessionProvider api={defaultNativeApi}>
      <SessionRuntime>
        <App />
      </SessionRuntime>
    </SessionProvider>
  </StrictMode>,
);
