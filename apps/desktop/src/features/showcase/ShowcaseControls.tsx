import { selectHostReady } from '@/session/selectors';
import { useSession } from '@/session/session-context';
import type { ShowcaseFrame } from '@/session/slices/workspace';
import controls from '@/shared/ui/controls.module.css';
import { Icon } from '@/shared/ui/Icon';
import { useVisualExport } from './hooks/useVisualExport';

const FRAMES: readonly { frame: ShowcaseFrame; label: string; title: string }[] = [
  { frame: 'free', label: 'Fit', title: 'Fit the window' },
  { frame: '16:9', label: '16:9', title: '16:9 frame' },
  { frame: '9:16', label: '9:16', title: '9:16 frame' },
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
      <div className={controls.segmented} role="group" aria-label="Frame">
        {FRAMES.map(({ frame, label, title }) => (
          <button
            key={frame}
            type="button"
            aria-label={label}
            aria-pressed={showcaseFrame === frame}
            title={title}
            onClick={() => setShowcaseFrame(frame)}
          >
            {label}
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
