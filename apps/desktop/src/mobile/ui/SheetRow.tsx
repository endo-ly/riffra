import { useEffect, useRef, type ButtonHTMLAttributes, type ReactNode } from 'react';
import { Icon } from '@/shared/ui/Icon';
import { Spinner } from '@/shared/ui/Spinner';
import styles from './SheetRow.module.css';

interface SheetRowProps extends Omit<ButtonHTMLAttributes<HTMLButtonElement>, 'value'> {
  label: ReactNode;
  /** What the row currently is set to, at its right edge. */
  value?: ReactNode;
  /** `opens` leads to another surface, `current` marks the chosen one of a list. */
  mark?: 'opens' | 'current';
  /** Makes the row a switch that is on or off. */
  checked?: boolean;
  /** What the row chose is being carried out. */
  busy?: boolean;
}

/** One line of a sheet that can be pressed. */
export function SheetRow({ label, value, mark, checked, busy = false, ...button }: SheetRowProps) {
  const ref = useRef<HTMLButtonElement>(null);
  const initialMark = useRef(mark);
  useEffect(() => {
    // A long list opens at its chosen row; choosing another leaves the list where it is.
    if (initialMark.current === 'current') ref.current?.scrollIntoView({ block: 'center' });
  }, []);
  return (
    <button
      ref={ref}
      type="button"
      className={styles.row}
      data-mark={mark}
      role={checked === undefined ? undefined : 'switch'}
      aria-checked={checked}
      aria-busy={busy || undefined}
      {...button}
    >
      <span className={styles.label}>{label}</span>
      {value !== undefined && <span className={styles.value}>{value}</span>}
      {checked !== undefined && <span className={styles.switch} />}
      {busy && <Spinner />}
      {mark && <Icon name={mark === 'opens' ? 'chevron' : 'check'} />}
    </button>
  );
}
