import { selectHostReady, useAtComputer, useMirror, useSessionActions, useView } from '@/session';
import controls from '@/shared/ui/controls.module.css';
import { Icon } from '@/shared/ui/Icon';
import { SHOWCASE_FRAMES } from './frames';
import { useVisualExport } from './hooks/useVisualExport';

/** The top bar's Showcase controls (styled by the bar through `className`): the screen frame, clean display, and the video export. */
export function ShowcaseControls({ className }: { className: string | undefined }) {
  const showcaseFrame = useView((view) => view.workspace.showcaseFrame);
  const { setShowcaseFrame, setShowcaseClean } = useSessionActions().workspace;
  const atComputer = useAtComputer();

  return (
    <div className={className}>
      <div className={controls.segmented} role="group" aria-label="Frame">
        {SHOWCASE_FRAMES.map(({ value, label }) => (
          <button
            key={value}
            type="button"
            aria-label={label}
            aria-pressed={showcaseFrame === value}
            title={value === 'free' ? 'Fit the window' : `${label} frame`}
            onClick={() => setShowcaseFrame(value)}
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
