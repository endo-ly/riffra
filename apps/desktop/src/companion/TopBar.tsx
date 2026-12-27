import { useEffect, useRef, useState } from 'react';
import {
  selectCanonical,
  selectHostReady,
  selectProjectState,
  useMirror,
  useSessionActions,
  useSessionSnapshot,
} from '@/session';
import { notify } from '@/shared/notify';
import { Icon } from '@/shared/ui/Icon';
import styles from './TopBar.module.css';

export function TopBar() {
  const connected = useMirror(selectHostReady);
  const projectState = useMirror(selectProjectState);
  const canonical = useMirror(selectCanonical);
  const { project } = useSessionActions();
  const snapshot = useSessionSnapshot();
  const [open, setOpen] = useState(false);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const panelRef = useRef<HTMLDivElement>(null);
  const activeProjectId = projectState?.activeProjectId ?? null;
  const activeName =
    projectState?.projects.find((project) => project.projectId === activeProjectId)?.name ??
    canonical?.session.projectName?.trim() ??
    'Untitled Project';
  const menuOpen = open && connected;

  useEffect(() => {
    if (!menuOpen) return undefined;
    const onPointerDown = (event: PointerEvent) => {
      const target = event.target as Node;
      if (triggerRef.current?.contains(target) || panelRef.current?.contains(target)) return;
      setOpen(false);
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== 'Escape') return;
      setOpen(false);
      triggerRef.current?.focus();
    };
    document.addEventListener('pointerdown', onPointerDown);
    document.addEventListener('keydown', onKeyDown);
    return () => {
      document.removeEventListener('pointerdown', onPointerDown);
      document.removeEventListener('keydown', onKeyDown);
    };
  }, [menuOpen]);

  const toggleMenu = () => {
    if (!connected || !projectState) return;
    setOpen((current) => {
      if (!current) {
        void project.refreshList().then((list) => {
          if (list) return;
          const error = snapshot().mirror.projectError;
          if (error) notify.error('Project list could not be loaded', { cause: error });
        });
      }
      return !current;
    });
  };

  const choose = async (projectId: string) => {
    setOpen(false);
    if (projectId === activeProjectId) return;
    const result = await project.open(projectId);
    if (result) return;
    const error = snapshot().mirror.projectError;
    if (error) notify.error('Project could not be opened', { cause: error });
  };

  return (
    <header className={styles.header}>
      <button
        ref={triggerRef}
        type="button"
        className={styles.projectButton}
        aria-haspopup="menu"
        aria-expanded={menuOpen}
        disabled={!connected || !projectState}
        onClick={toggleMenu}
      >
        <span className={styles.projectName}>{activeName}</span>
        <Icon name="chevron" className={styles.chevron} />
      </button>
      <span className={styles.connection} role="status">
        <i className={styles.dot} data-connected={connected || undefined} aria-hidden="true" />
        {connected ? 'Connected' : 'Reconnecting…'}
      </span>
      {menuOpen && projectState && (
        <div ref={panelRef} className={styles.menu} role="menu" aria-label="Projects">
          <p className={styles.note}>Opens on the computer too</p>
          <div className={styles.projectList}>
            {projectState.projects.map((project) => {
              const current = project.projectId === projectState.activeProjectId;
              return (
                <button
                  key={project.projectId}
                  type="button"
                  role="menuitemradio"
                  aria-checked={current}
                  className={styles.project}
                  disabled={!connected}
                  onClick={() => void choose(project.projectId)}
                >
                  <span className={styles.optionName}>{project.name}</span>
                  {current && <Icon name="check" />}
                </button>
              );
            })}
            {projectState.projects.length === 0 && <p className={styles.empty}>No Projects</p>}
          </div>
        </div>
      )}
    </header>
  );
}
