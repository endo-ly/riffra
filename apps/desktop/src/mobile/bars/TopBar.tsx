import type { ReactNode } from 'react';
import { SHOWCASE_FRAMES } from '@/features/showcase/frames';
import {
  selectActiveProjectId,
  selectProjectState,
  useActiveSession,
  useMirror,
  useSessionActions,
  useView,
  type WorkspaceViewMode,
} from '@/session';
import { Icon } from '@/shared/ui/Icon';
import { Segmented } from '../ui/Segmented';
import styles from './TopBar.module.css';

const VIEWS: readonly { value: WorkspaceViewMode; label: string }[] = [
  { value: 'edit', label: 'Edit' },
  { value: 'showcase', label: 'Showcase' },
];

export function TopBar({
  children,
  onOpenSongs,
  onOpenMenu,
}: {
  /** Sits between the song and the views. */
  children: ReactNode;
  onOpenSongs: () => void;
  onOpenMenu: () => void;
}) {
  const viewMode = useView((view) => view.workspace.viewMode);
  const { setViewMode } = useSessionActions().workspace;
  const projectName = useActiveSession((active) => active.session.projectName?.trim());
  const listedName = useMirror((mirror) => {
    const id = selectActiveProjectId(mirror);
    return selectProjectState(mirror)?.projects.find((project) => project.projectId === id)?.name;
  });

  return (
    <header className={styles.bar}>
      <button type="button" className={styles.song} aria-haspopup="dialog" onClick={onOpenSongs}>
        <span>{projectName || listedName || 'Untitled Project'}</span>
        <Icon name="chevron" />
      </button>
      {children}
      {viewMode === 'showcase' && <FrameButton />}
      <Segmented label="View" options={VIEWS} value={viewMode} onChange={setViewMode} />
      <button
        type="button"
        className={styles.menu}
        aria-label="Menu"
        aria-haspopup="dialog"
        onClick={onOpenMenu}
      >
        <Icon name="more" />
      </button>
    </header>
  );
}

/** Shows the current Showcase frame; each press moves to the next one. */
function FrameButton() {
  const current = useView((view) => view.workspace.showcaseFrame);
  const { setShowcaseFrame } = useSessionActions().workspace;
  const index = SHOWCASE_FRAMES.findIndex(({ value }) => value === current);
  const next = SHOWCASE_FRAMES[(index + 1) % SHOWCASE_FRAMES.length];
  return (
    <button
      type="button"
      className={styles.frame}
      aria-label={`Frame: ${SHOWCASE_FRAMES[index]?.label}`}
      onClick={() => next && setShowcaseFrame(next.value)}
    >
      <span>{SHOWCASE_FRAMES[index]?.label}</span>
    </button>
  );
}
