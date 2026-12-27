import { useRef, type CSSProperties } from 'react';
import {
  isTrackInstrumentPlayable,
  selectHostReady,
  selectRuntimeReady,
  selectTrack,
  useAtComputer,
  useMirror,
  useMissingDeviceIds,
  useView,
} from '@/session';
import { useLivePlay } from '@/features/live-input/hooks/useLivePlay';
import { LiveInputToggle } from '@/features/live-input/LiveInputToggle';
import { TimelineView } from '@/features/timeline/TimelineView';
import { TRACK_HEADER_WIDTH } from '@/features/timeline/model/timeline-layout';
import { useWorkspaceShortcuts } from '@/app/workspace/hooks/useWorkspaceShortcuts';
import { WorkspaceLowerArea } from './WorkspaceLowerArea';
import styles from './EditorWorkspace.module.css';

export function EditorWorkspace({ onOpenMixdown }: { onOpenMixdown: () => void }) {
  const workspaceRef = useRef<HTMLElement>(null);
  const atComputer = useAtComputer();
  const focusedTrackId = useView((view) => view.workspace.focusedTrackId);
  const playSurfaceOpen = useView(
    ({ workspace }) => workspace.lower.view === 'playSurface' && !workspace.lower.collapsed,
  );
  const hostReady = useMirror(selectHostReady);
  const runtimeReady = useMirror(selectRuntimeReady);
  const track = useMirror((mirror) => selectTrack(mirror, focusedTrackId));
  const playable = isTrackInstrumentPlayable(track, useMissingDeviceIds());
  const livePlay = useLivePlay({
    track,
    runtimeReady,
    hostConnected: hostReady,
    playable,
    surfaceOpen: playSurfaceOpen,
  });
  useWorkspaceShortcuts(atComputer ? livePlay.toggleComputerKeyboard : null);
  return (
    <section
      ref={workspaceRef}
      className={styles.workspace}
      aria-label="Arrange timeline"
      data-arrange-workspace
      style={{ '--header-width': `${TRACK_HEADER_WIDTH}px` } as CSSProperties}
    >
      <TimelineView toolbarAccessory={atComputer && <LiveInputToggle play={livePlay} />} />
      <WorkspaceLowerArea
        play={livePlay}
        workspaceRef={workspaceRef}
        onOpenMixdown={onOpenMixdown}
      />
    </section>
  );
}
