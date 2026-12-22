import controls from '@/shared/ui/controls.module.css';
import { InlineMessage } from '@/shared/ui/message/InlineMessage';
import styles from './History.module.css';
import { originLabel, type HistoryRow } from '@/model/revision-rows';

interface RevisionListProps {
  rows: HistoryRow[];
  selectedRowId: string | null;
  loading: boolean;
  error: string | null;
  restoring: boolean;
  onSelectRow: (rowId: string) => void;
  onToggleRun: (runKey: string) => void;
  onRestore: (revision: number) => void;
}

const timeFormat = new Intl.DateTimeFormat(undefined, {
  hour: '2-digit',
  minute: '2-digit',
  hour12: false,
});

const fullDateFormat = new Intl.DateTimeFormat(undefined, {
  dateStyle: 'medium',
  timeStyle: 'short',
});

function formatTime(createdAtMs: number): string {
  if (!Number.isFinite(createdAtMs) || createdAtMs <= 0) return '—';
  return timeFormat.format(new Date(createdAtMs));
}

function formatFullDate(createdAtMs: number): string | undefined {
  if (!Number.isFinite(createdAtMs) || createdAtMs <= 0) return undefined;
  return fullDateFormat.format(new Date(createdAtMs));
}

export function RevisionList({
  rows,
  selectedRowId,
  loading,
  error,
  restoring,
  onSelectRow,
  onToggleRun,
  onRestore,
}: RevisionListProps) {
  const selectedRow = rows.find((row) => row.id === selectedRowId) ?? null;
  const restoreRevision =
    selectedRow !== null && selectedRow.kind !== 'unreflected' && !selectedRow.isCurrent
      ? selectedRow.restoreRevision
      : null;

  return (
    <section className={styles.versionsPane} aria-label="Versions">
      <header className={styles.paneHeader}>
        <h3 className={styles.paneTitle}>Versions</h3>
      </header>
      {error ? (
        <div className={styles.empty}>
          <InlineMessage tone="danger">{error}</InlineMessage>
        </div>
      ) : rows.length === 0 ? (
        <div className={styles.empty}>
          <p className={controls.placeholder}>
            {loading ? 'Loading versions…' : 'No versions recorded yet.'}
          </p>
        </div>
      ) : (
        <ul className={styles.list} aria-label="Revision list">
          {rows.map((row) => {
            const selected = row.id === selectedRowId;
            if (row.kind === 'unreflected') {
              return (
                <li
                  key={row.id}
                  className={styles.revisionItem}
                  data-selected={selected || undefined}
                >
                  <button
                    type="button"
                    className={styles.rowButton}
                    aria-pressed={selected}
                    onClick={() => onSelectRow(row.id)}
                  >
                    <span className={styles.rowIdentity}>
                      <span className={styles.origin}>Not in score.yaml</span>
                    </span>
                  </button>
                </li>
              );
            }
            const runKey = row.runKey;
            const groupedChild = row.kind === 'single' && runKey !== null;
            const originText = originLabel(row.origin);
            return (
              <li
                key={row.id}
                className={styles.revisionItem}
                data-selected={selected || undefined}
                data-grouped={groupedChild || undefined}
                data-current={row.isCurrent || undefined}
                data-score-base={row.isScoreBase || undefined}
              >
                <button
                  type="button"
                  className={styles.rowButton}
                  aria-pressed={selected}
                  title={formatFullDate(row.revision.createdAtMs)}
                  onClick={() => onSelectRow(row.id)}
                >
                  <span className={styles.rowIdentity}>
                    {row.isCurrent && (
                      <>
                        <span className={styles.currentDot} aria-hidden="true" />
                        <span className={styles.currentBadge}>Current</span>
                      </>
                    )}
                    <span className={styles.origin}>{originText}</span>
                    {row.isScoreBase && row.origin !== 'scoreFile' && (
                      <span className={styles.scoreBaseBadge}>score.yaml</span>
                    )}
                  </span>
                  <span className={styles.timestamp}>{formatTime(row.revision.createdAtMs)}</span>
                </button>
                {row.isRunStart && row.runCount > 1 && runKey !== null && (
                  <button
                    type="button"
                    className={styles.toggleButton}
                    aria-expanded={row.expanded}
                    aria-label={`${row.expanded ? 'Collapse' : 'Expand'} ${row.runCount} ${originText} revisions`}
                    onClick={() => onToggleRun(runKey)}
                  >
                    {row.expanded ? `▾ ${row.runCount}` : `▸ ${row.runCount}`}
                  </button>
                )}
              </li>
            );
          })}
        </ul>
      )}
      {restoreRevision !== null && (
        <footer className={styles.footer}>
          <button
            type="button"
            className={`${controls.smallButton} ${controls.accent}`}
            disabled={restoring}
            onClick={() => onRestore(restoreRevision)}
          >
            {restoring ? 'Restoring…' : 'Restore this version'}
          </button>
        </footer>
      )}
    </section>
  );
}
