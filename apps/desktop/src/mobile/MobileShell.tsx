import { useCallback, useState } from 'react';
import { ShowcaseView } from '@/features/showcase/ShowcaseView';
import type { TrackId } from '@/model/generated';
import { ActiveSessionBoundary, useMirror, useView } from '@/session';
import { ToastStack } from '@/shared/ui/message/ToastStack';
import { StatusStrip } from './bars/StatusStrip';
import { TopBar } from './bars/TopBar';
import { Transport } from './bars/Transport';
import { ConnectionScreen } from './ConnectionScreen';
import { EditScreen } from './edit/EditScreen';
import { useLandscape } from './hooks/useLandscape';
import styles from './MobileShell.module.css';
import { MobileSheet, type SheetTarget } from './sheets/MobileSheet';

/** The phone screen: one view between the bars. On its side the transport moves into the top bar. */
export default function MobileShell({ onOpenDesktopView }: { onOpenDesktopView?: () => void }) {
  return (
    <main className={styles.shell}>
      <ActiveSessionBoundary fallback={<ConnectionScreen />}>
        <SongScreen onOpenDesktopView={onOpenDesktopView} />
      </ActiveSessionBoundary>
      <ToastStack />
    </main>
  );
}

function SongScreen({ onOpenDesktopView }: { onOpenDesktopView?: () => void }) {
  const showcaseFrame = useView((view) => view.workspace.showcaseFrame);
  const viewMode = useView((view) => view.workspace.viewMode);
  const projectGeneration = useMirror((mirror) => mirror.projectScope.generation);
  const landscape = useLandscape();
  const [sheet, setSheet] = useState<SheetTarget | null>(null);
  const openTrack = useCallback((trackId: TrackId) => setSheet({ kind: 'track', trackId }), []);

  return (
    <>
      <TopBar
        onOpenSongs={() => setSheet({ kind: 'songs' })}
        onOpenMenu={() => setSheet({ kind: 'menu' })}
      >
        {landscape && <Transport />}
      </TopBar>
      <StatusStrip />
      <div className={styles.view}>
        {viewMode === 'showcase' ? (
          <ShowcaseView frame={showcaseFrame} allowColorModeChange={false} />
        ) : (
          <EditScreen key={projectGeneration} onOpenTrack={openTrack} />
        )}
      </div>
      {!landscape && (
        <footer className={styles.transportBar}>
          <Transport />
        </footer>
      )}
      {sheet && (
        <MobileSheet target={sheet} onOpen={setSheet} onOpenDesktopView={onOpenDesktopView} />
      )}
    </>
  );
}
