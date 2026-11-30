import { selectHostReady } from '@/session/selectors';
import { useSession } from '@/session/session-context';
import type { ShowcaseFrame } from '@/session/slices/workspace';
import { Icon } from '@/shared/ui/Icon';
import { useVisualExport } from './hooks/useVisualExport';
import styles from './ShowcaseControls.module.css';

const FRAMES: readonly { frame: ShowcaseFrame; icon: string; title: string }[] = [
  { frame: 'free', icon: 'maximize', title: 'Fit the window' },
  { frame: '16:9', icon: 'frameLandscape', title: '16:9 frame' },
  { frame: '9:16', icon: 'framePortrait', title: '9:16 frame' },
];

/** The top bar's Showcase controls (styled by the bar through `className`): the screen frame, clean display, and the video export. */
export function ShowcaseControls({ className }: { className: string }) {
  const showcaseFrame = useSession((state) => state.workspace.showcaseFrame);
  const setShowcaseFrame = useSession((state) => state.workspace.setShowcaseFrame);
  const setShowcaseClean = useSession((state) => state.workspace.setShowcaseClean);
  const exportBlocked = useSession(
    (state) => !selectHostReady(state) || state.project.switching || state.jobs.active !== null,
  );
  const exportForVideo = useVisualExport();

  return (
    <div className={className}>
      <div className={styles.group} role="group" aria-label="Frame">
        {FRAMES.map(({ frame, icon, title }) => (
          <button
            key={frame}
            type="button"
            aria-label={frame === 'free' ? 'Free' : frame}
            aria-pressed={showcaseFrame === frame}
            title={title}
            onClick={() => setShowcaseFrame(frame)}
          >
            <Icon name={icon} />
          </button>
        ))}
      </div>
      <button
        type="button"
        aria-label="Clean display"
        title="Clean display (H)"
        onClick={() => setShowcaseClean(true)}
      >
        <Icon name="cleanDisplay" />
      </button>
      <button
        type="button"
        aria-label="Export for Video"
        title="Export for Video"
        disabled={exportBlocked}
        onClick={() => void exportForVideo()}
      >
        <Icon name="exportVideo" />
      </button>
    </div>
  );
}
