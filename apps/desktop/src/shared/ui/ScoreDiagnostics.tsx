import type { ScoreDiagnostic } from '@/model/generated';
import styles from './ScoreDiagnostics.module.css';

const MAX_DIAGNOSTICS = 5;

/** The first problems found in a Score, each with its place in the document. */
export function ScoreDiagnostics({ diagnostics }: { diagnostics: readonly ScoreDiagnostic[] }) {
  return (
    <ul className={styles.diagnostics}>
      {diagnostics.slice(0, MAX_DIAGNOSTICS).map((diagnostic, index) => (
        <li key={`${diagnostic.path}-${index}`}>
          <code>
            {diagnostic.path || 'score'}
            {diagnostic.line > 0 ? `:${diagnostic.line}:${diagnostic.column}` : ''}
          </code>{' '}
          {diagnostic.message}
        </li>
      ))}
    </ul>
  );
}
