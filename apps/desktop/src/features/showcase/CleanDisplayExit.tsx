import { useEffect, useRef, useState } from 'react';
import { useSession } from '@/session/session-context';
import { Icon } from '@/shared/ui/Icon';
import styles from './CleanDisplayExit.module.css';

const HIDE_DELAY_MS = 2000;

/**
 * The way back from clean display. It stays out of a recording: it appears
 * while the pointer moves over the Showcase and hides again shortly after.
 */
export function CleanDisplayExit() {
  const setShowcaseClean = useSession((state) => state.workspace.setShowcaseClean);
  const buttonRef = useRef<HTMLButtonElement>(null);
  const [visible, setVisible] = useState(false);

  useEffect(() => {
    const area = buttonRef.current?.parentElement;
    if (!area) return;
    let timer: number | undefined;
    const hide = () => {
      window.clearTimeout(timer);
      setVisible(false);
    };
    const show = () => {
      setVisible(true);
      window.clearTimeout(timer);
      timer = window.setTimeout(hide, HIDE_DELAY_MS);
    };
    area.addEventListener('pointermove', show);
    area.addEventListener('pointerleave', hide);
    return () => {
      window.clearTimeout(timer);
      area.removeEventListener('pointermove', show);
      area.removeEventListener('pointerleave', hide);
    };
  }, []);

  return (
    <button
      ref={buttonRef}
      type="button"
      className={styles.exit}
      hidden={!visible}
      aria-label="Exit clean display"
      title="Exit clean display (H)"
      onClick={() => setShowcaseClean(false)}
    >
      <Icon name="close" />
      Exit clean display
    </button>
  );
}
