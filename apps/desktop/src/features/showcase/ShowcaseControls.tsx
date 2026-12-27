import {
  selectHostReady,
  useAtComputer,
  useMirror,
  useSessionActions,
  useView,
  type ShowcaseFrame,
} from '@/session';
import controls from '@/shared/ui/controls.module.css';
import { Icon } from '@/shared/ui/Icon';
import { useVisualExport } from './hooks/useVisualExport';
import { ThemeMenu } from './ThemeMenu';

const FRAMES: readonly { frame: ShowcaseFrame; label: string; title: string }[] = [
  { frame: 'free', label: 'Fit', title: 'Fit the window' },
  { frame: '16:9', label: '16:9', title: '16:9 frame' },
  { frame: '9:16', label: '9:16', title: '9:16 frame' },
];

/** The top bar's Showcase controls (styled by the bar through `className`): the theme, the screen frame, clean display, and the video export. */
export function ShowcaseControls({ className }: { className: string | undefined }) {
  const showcaseFrame = useView((view) => view.workspace.showcaseFrame);
  const { setShowcaseFrame, setShowcaseClean } = useSessionActions().workspace;
  const atComputer = useAtComputer();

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
      <ThemeMenu />
      <button
        type="button"
        aria-label="Clean display"
        title="Clean display (H)"
        onClick={() => setShowcaseClean(true)}
      >
        <Icon name="cleanDisplay" />
      </button>
      {atComputer && <VisualExportButton />}
    </div>
  );
}

function VisualExportButton() {
  const blocked = useMirror(
    (mirror) =>
      !selectHostReady(mirror) || mirror.projectSwitching || mirror.foregroundJobId !== null,
  );
  const exportForVideo = useVisualExport();
  return (
    <button
      type="button"
      aria-label="Export for Video"
      title="Export for Video"
      disabled={blocked}
      onClick={() => void exportForVideo()}
    >
      <Icon name="exportVideo" />
    </button>
  );
}
