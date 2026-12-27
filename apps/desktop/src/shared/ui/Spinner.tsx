import styles from './Spinner.module.css';

/** Shows that work is in progress; the surrounding element names it. */
export function Spinner() {
  return <span className={styles.spinner} aria-hidden="true" />;
}
