import { AppShell } from './AppShell';

export default function App({ onOpenMobileView }: { onOpenMobileView?: () => void }) {
  return <AppShell onOpenMobileView={onOpenMobileView} />;
}
