import { lazy, Suspense } from 'react';
import { selectShowcaseClean, useSessionActions, useView } from '@/session';
import { errorText } from '@/shared/errors';
import { InlineMessage } from '@/shared/ui/message/InlineMessage';
import { CleanDisplayExit } from './CleanDisplayExit';
import { useVisualSnapshot } from './hooks/useVisualSnapshot';
import styles from './ShowcaseWorkspace.module.css';

/** The renderer and its fonts load the first time Showcase has something to draw. */
const ShowcaseStage = lazy(() =>
  import('./ShowcaseStage').then(
    (module) => ({ default: module.ShowcaseStage }),
    (error: unknown) => ({ default: () => <ShowcaseUnavailable error={error} /> }),
  ),
);

/** Fills the work area with the visualizer for the active Project. */
export function ShowcaseWorkspace() {
  const { snapshot, loading } = useVisualSnapshot();
  const colorMode = useView((view) => view.workspace.showcaseColorMode);
  const setColorMode = useSessionActions().workspace.setShowcaseColorMode;
  const frame = useView((view) => view.workspace.showcaseFrame);
  const clean = useView(selectShowcaseClean);

  return (
    <section className={styles.showcase} aria-label="Showcase" data-showcase-workspace>
      {snapshot ? (
        <Suspense fallback={<ShowcasePreparing />}>
          <ShowcaseStage
            snapshot={snapshot}
            colorMode={colorMode}
            onColorModeChange={setColorMode}
            frame={frame}
            // Video frames and clean display show the legend alone, so no select can hold focus there.
            allowColorModeChange={frame === 'free' && !clean}
          />
        </Suspense>
      ) : loading ? (
        <ShowcasePreparing />
      ) : (
        <div className={styles.empty}>
          <h2>Nothing to visualize yet</h2>
          <p>Add a clip to the arrangement, then return here to watch the music play.</p>
        </div>
      )}
      {clean && <CleanDisplayExit />}
    </section>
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
