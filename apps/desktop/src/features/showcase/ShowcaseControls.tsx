import {
  selectHostReady,
  useMirror,
  useSessionActions,
  useView,
  type ShowcaseFrame,
} from '@/session';
import controls from '@/shared/ui/controls.module.css';
import { Icon } from '@/shared/ui/Icon';
import { useVisualExport } from './hooks/useVisualExport';

const FRAMES: readonly { frame: ShowcaseFrame; label: string; title: string }[] = [
  { frame: 'free', label: 'Fit', title: 'Fit the window' },
  { frame: '16:9', label: '16:9', title: '16:9 frame' },
  { frame: '9:16', label: '9:16', title: '9:16 frame' },
];

/** The top bar's Showcase controls (styled by the bar through `className`): the screen frame, clean display, and the video export. */
export function ShowcaseControls({ className }: { className: string | undefined }) {
  const showcaseFrame = useView((view) => view.workspace.showcaseFrame);
  const { setShowcaseFrame, setShowcaseClean } = useSessionActions().workspace;
  const exportBlocked = useMirror(
    (mirror) =>
      !selectHostReady(mirror) || mirror.projectSwitching || mirror.foregroundJobId !== null,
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
