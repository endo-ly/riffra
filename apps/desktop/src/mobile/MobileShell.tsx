import { useCallback, useState } from 'react';
import { ShowcaseView } from '@/features/showcase/ShowcaseView';
import type { TrackId } from '@/model/generated';
import { ActiveSessionBoundary, useMirror, useView } from '@/session';
import { ToastStack } from '@/shared/ui/message/ToastStack';
import { StatusStrip } from './bars/StatusStrip';
import { TopBar } from './bars/TopBar';
import { TransportBar } from './bars/TransportBar';
import { ConnectionScreen } from './ConnectionScreen';
import { EditScreen } from './edit/EditScreen';
import styles from './MobileShell.module.css';
import { MobileSheet, type SheetTarget } from './sheets/MobileSheet';

/** The phone screen: a top bar, one view and a transport bar, the same in either orientation. */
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
  const [sheet, setSheet] = useState<SheetTarget | null>(null);
  const openTrack = useCallback((trackId: TrackId) => setSheet({ kind: 'track', trackId }), []);

  return (
    <>
      <TopBar
        onOpenSongs={() => setSheet({ kind: 'songs' })}
        onOpenMenu={() => setSheet({ kind: 'menu' })}
      />
      <StatusStrip />
      <div className={styles.view}>
        {viewMode === 'showcase' ? (
          <ShowcaseView frame={showcaseFrame} allowColorModeChange={false} />
        ) : (
          <EditScreen key={projectGeneration} onOpenTrack={openTrack} />
        )}
      </div>
      <TransportBar />
      {sheet && (
        <MobileSheet target={sheet} onOpen={setSheet} onOpenDesktopView={onOpenDesktopView} />
      )}
    </>
  );
}
