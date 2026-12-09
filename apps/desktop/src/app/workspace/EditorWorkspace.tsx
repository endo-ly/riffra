import { useRef, type CSSProperties } from 'react';
import { useSession } from '@/session/session-context';
import {
  selectHostReady,
  selectRuntimeReady,
  selectTrackInstrumentPlayable,
  selectTrack,
} from '@/session/selectors';
import { useLivePlay } from '@/features/live-input/hooks/useLivePlay';
import { LiveInputToggle } from '@/features/live-input/LiveInputToggle';
import { TimelineView } from '@/features/timeline/TimelineView';
import { TRACK_HEADER_WIDTH } from '@/features/timeline/model/timeline-layout';
import { useWorkspaceShortcuts } from '@/app/workspace/hooks/useWorkspaceShortcuts';
import { WorkspaceLowerArea } from './WorkspaceLowerArea';
import styles from './EditorWorkspace.module.css';

export function EditorWorkspace() {
  const workspaceRef = useRef<HTMLElement>(null);
  const focusedTrackId = useSession((state) => state.workspace.focusedTrackId);
  const playSurfaceOpen = useSession(
    (state) => state.workspace.lower.view === 'playSurface' && !state.workspace.lower.collapsed,
  );
  const hostReady = useSession(selectHostReady);
  const runtimeReady = useSession(selectRuntimeReady);
  const track = useSession((state) => selectTrack(state, focusedTrackId));
  const playable = useSession((state) => selectTrackInstrumentPlayable(state, focusedTrackId));
  const livePlay = useLivePlay({
    track,
    runtimeReady,
    hostConnected: hostReady,
    playable,
    surfaceOpen: playSurfaceOpen,
  });
  useWorkspaceShortcuts(livePlay.toggleComputerKeyboard);
  return (
    <section
      ref={workspaceRef}
      className={styles.workspace}
      aria-label="Arrange timeline"
      data-arrange-workspace
      style={{ '--header-width': `${TRACK_HEADER_WIDTH}px` } as CSSProperties}
    >
      <TimelineView toolbarAccessory={<LiveInputToggle play={livePlay} />} />
      <WorkspaceLowerArea play={livePlay} workspaceRef={workspaceRef} />
    </section>
  );
}
