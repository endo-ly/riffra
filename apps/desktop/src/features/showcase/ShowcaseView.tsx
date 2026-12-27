import { lazy, Suspense } from 'react';
import { useSessionActions, useView, type ShowcaseFrame } from '@/session';
import { errorText } from '@/shared/errors';
import { InlineMessage } from '@/shared/ui/message/InlineMessage';
import { useVisualSnapshot } from './hooks/useVisualSnapshot';
import styles from './ShowcaseWorkspace.module.css';

/** The renderer and its fonts load the first time Showcase has something to draw. */
const ShowcaseStage = lazy(() =>
  import('./ShowcaseStage').then(
    (module) => ({ default: module.ShowcaseStage }),
    (error: unknown) => ({ default: () => <ShowcaseUnavailable error={error} /> }),
  ),
);

interface ShowcaseViewProps {
  frame: ShowcaseFrame;
  /** Whether the theme itself offers the color mode choice. */
  allowColorModeChange: boolean;
}

/** The visualizer for the active Project, or why there is nothing to watch. */
export function ShowcaseView({ frame, allowColorModeChange }: ShowcaseViewProps) {
  const { snapshot, loading } = useVisualSnapshot();
  const colorMode = useView((view) => view.workspace.showcaseColorMode);
  const setColorMode = useSessionActions().workspace.setShowcaseColorMode;

  if (snapshot)
    return (
      <Suspense fallback={<ShowcasePreparing />}>
        <ShowcaseStage
          snapshot={snapshot}
          colorMode={colorMode}
          onColorModeChange={setColorMode}
          frame={frame}
          allowColorModeChange={allowColorModeChange}
        />
      </Suspense>
    );
  if (loading) return <ShowcasePreparing />;
  return (
    <div className={styles.empty}>
      <h2>Nothing to visualize yet</h2>
      <p>Add a clip to the arrangement, then return here to watch the music play.</p>
    </div>
  );
}

function ShowcasePreparing() {
  return (
    <div className={styles.status} role="status" aria-live="polite">
      <span>Preparing Showcase…</span>
    </div>
  );
}

function ShowcaseUnavailable({ error }: { error: unknown }) {
  return (
    <div className={styles.empty}>
      <h2>Could not load the Showcase view</h2>
      <InlineMessage tone="danger">{errorText(error)}</InlineMessage>
    </div>
  );
}
