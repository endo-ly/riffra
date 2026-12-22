import type { NativeApi } from '@/native/native-api';
import { defaultNativeApi } from '@/native/api';
import { SessionProvider } from '@/session';
import { AppShell } from './AppShell';

export default function App({ api = defaultNativeApi }: { api?: NativeApi } = {}) {
  return (
    <SessionProvider api={api}>
      <AppShell />
    </SessionProvider>
  );
}
