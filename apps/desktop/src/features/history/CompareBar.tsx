import clsx from 'clsx';
import type { AuditionStatus } from '@/model/generated';
import controls from '@/shared/ui/controls.module.css';
import styles from './History.module.css';

interface CompareBarProps {
  /** Revision the selected change compares from. */
  from: number;
  audition: AuditionStatus;
  onBefore: () => void;
  onNow: () => void;
}

/** Switches playback between the version before the change and the head in the looped range. */
export function CompareBar({ from, audition, onBefore, onNow }: CompareBarProps) {
  const preparing = audition.state === 'preparing';
  const beforeActive = audition.state !== 'idle' && audition.revision === from;

  return (
    <div className={styles.compareBar} role="group" aria-label="Compare versions">
      <button
        type="button"
        className={clsx(controls.smallButton, beforeActive && controls.accent)}
        aria-pressed={beforeActive}
        disabled={preparing}
        onClick={onBefore}
      >
        <span>Before (#{from})</span>
        {preparing && <span>Preparing…</span>}
      </button>
      <button
        type="button"
        className={clsx(controls.smallButton, audition.state === 'idle' && controls.accent)}
        aria-pressed={audition.state === 'idle'}
        onClick={onNow}
      >
        Now
      </button>
    </div>
  );
}
