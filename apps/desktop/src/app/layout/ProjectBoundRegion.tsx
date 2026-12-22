import type { ReactNode } from 'react';
import { selectHostReady, useMirror } from '@/session';
import styles from './ProjectBoundRegion.module.css';

/** Rebuilds its content for each Project and disables its controls while the Host is away. */
export function ProjectBoundRegion({ children }: { children: ReactNode }) {
  const connected = useMirror(selectHostReady);
  const generation = useMirror((mirror) => mirror.projectScope.generation);
  return (
    <fieldset key={generation} className={styles.projectBoundRegion} disabled={!connected}>
      {children}
    </fieldset>
  );
}
