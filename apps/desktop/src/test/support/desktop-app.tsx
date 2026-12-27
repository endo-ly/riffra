import { render, type RenderOptions, type RenderResult } from '@testing-library/react';
import App from '@/app/App';
import { SessionProvider, SessionRuntime } from '@/session';
import type { FakeNativeApi } from './fake-native-api';

function DesktopApp({
  api,
  onOpenMobileView,
}: {
  api: FakeNativeApi;
  onOpenMobileView?: () => void;
}) {
  return (
    <SessionProvider api={api}>
      <SessionRuntime>
        <App onOpenMobileView={onOpenMobileView} />
      </SessionRuntime>
    </SessionProvider>
  );
}

export function renderDesktopApp(
  api: FakeNativeApi,
  options: Omit<RenderOptions, 'wrapper'> & { onOpenMobileView?: () => void } = {},
): RenderResult {
  const { onOpenMobileView, ...renderOptions } = options;
  return render(<DesktopApp api={api} onOpenMobileView={onOpenMobileView} />, renderOptions);
}
