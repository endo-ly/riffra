import { VISUAL_THEMES, visualThemeEntry } from '@riffra/visual-renderer';
import { useSessionActions, useView } from '@/session';
import { Icon } from '@/shared/ui/Icon';
import styles from './ThemeList.module.css';

/** Every Showcase theme with its description, the current one marked. */
export function ThemeList({ large = false }: { large?: boolean }) {
  const current = visualThemeEntry(useView((view) => view.workspace.showcaseThemeId));
  const { setShowcaseThemeId } = useSessionActions().workspace;
  return (
    <div
      className={large ? `${styles.themes} ${styles.large}` : styles.themes}
      role="group"
      aria-label="Showcase theme"
    >
      {VISUAL_THEMES.map(({ id, name, description }) => (
        <button
          key={id}
          type="button"
          className={styles.theme}
          aria-pressed={id === current.id}
          onClick={() => setShowcaseThemeId(id)}
        >
          <strong>{name}</strong>
          <small>{description}</small>
          {id === current.id && <Icon name="check" />}
        </button>
      ))}
    </div>
  );
}
