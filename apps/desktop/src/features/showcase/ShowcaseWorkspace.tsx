import { selectShowcaseClean, useView } from '@/session';
import { CleanDisplayExit } from './CleanDisplayExit';
import { ShowcaseView } from './ShowcaseView';
import styles from './ShowcaseWorkspace.module.css';

/** Fills the work area with the visualizer for the active Project. */
export function ShowcaseWorkspace() {
  const frame = useView((view) => view.workspace.showcaseFrame);
  const clean = useView(selectShowcaseClean);

  return (
    <section className={styles.showcase} aria-label="Showcase" data-showcase-workspace>
      {/* Video frames and clean display show the legend alone, so no select can hold focus there. */}
      <ShowcaseView frame={frame} allowColorModeChange={frame === 'free' && !clean} />
      {clean && <CleanDisplayExit />}
    </section>
  );
}
