import { COLOR_MODES } from '@riffra/visual-renderer';
import { ThemePicker } from '@/features/showcase/ThemePicker';
import { useSessionActions, useView } from '@/session';
import { Segmented } from '../ui/Segmented';
import styles from './sheets.module.css';

/** How Showcase is colored and which theme draws it, chosen while it keeps playing. */
export function VisualSheet() {
  const frame = useView((view) => view.workspace.showcaseFrame);
  const colorMode = useView((view) => view.workspace.showcaseColorMode);
  const { setShowcaseColorMode } = useSessionActions().workspace;
  return (
    <>
      <div className={styles.choice}>
        <span>Color by</span>
        <Segmented
          label="Color by"
          options={COLOR_MODES}
          value={colorMode}
          disabled={frame !== 'free'}
          onChange={setShowcaseColorMode}
        />
      </div>
      <div className={styles.themes}>
        <ThemePicker />
      </div>
    </>
  );
}
