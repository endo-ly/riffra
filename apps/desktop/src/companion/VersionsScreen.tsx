import { useMemo, useState } from 'react';
import { sessionEndTick } from '@/model/clip-time';
import { formatBarRange, formatGroupSubject, formatGroupSummary } from '@/model/change-label';
import { resolveHistorySelection } from '@/model/revision-rows';
import {
  historyDiffTarget,
  selectCanonical,
  selectSession,
  useMirror,
  useSessionActions,
  useSessionQuery,
} from '@/session';
import { formatRevisionTime } from './model/format';
import { compareRevisions, historyRowOrigin } from './model/versions';
import styles from './VersionsScreen.module.css';

export function VersionsScreen({
  disabled,
  onCompare,
}: {
  disabled: boolean;
  onCompare: (a: number, b: number) => void;
}) {
  const session = useMirror(selectSession);
  const canonical = useMirror(selectCanonical);
  const restoring = useMirror((mirror) => mirror.historyRestoring);
  const { history, project } = useSessionActions();
  const list = useSessionQuery('historyList');
  const [selectedRowId, setSelectedRowId] = useState<string | null>(null);
  const unreflected = canonical?.history.unreflected ?? false;
  const { rows, selectedRow } = useMemo(
    () => resolveHistorySelection(list.data, { unreflected, selectedRowId }),
    [list.data, selectedRowId, unreflected],
  );
  const diff = useSessionQuery(historyDiffTarget(selectedRow));
  if (!session) return null;
  const canUndo = canonical?.history.canUndo ?? false;
  const canRedo = canonical?.history.canRedo ?? false;
  const comparison = selectedRow ? compareRevisions(selectedRow) : null;
  const restoreRevision =
    selectedRow && selectedRow.kind !== 'unreflected' ? selectedRow.restoreRevision : null;
  const activeDiff = diff.data;

  return (
    <section className={styles.screen} aria-label="Versions">
      <div className={styles.toolbar} role="group" aria-label="History actions">
        <button
          type="button"
          className={styles.action}
          disabled={disabled || !canUndo}
          onClick={() => void project.undo()}
        >
          Undo
        </button>
        <button
          type="button"
          className={styles.action}
          disabled={disabled || !canRedo}
          onClick={() => void project.redo()}
        >
          Redo
        </button>
      </div>
      {list.loading && !list.data ? (
        <p className={styles.status}>Loading…</p>
      ) : list.error ? (
        <p className={styles.error} role="alert">
          {list.error}
        </p>
      ) : rows.length === 0 ? (
        <p className={styles.status}>No versions recorded yet.</p>
      ) : (
        <ul className={styles.list} aria-label="Versions">
          {rows.map((row) => {
            const selected = row.id === selectedRowId;
            const headMeta = list.data?.entries.find((entry) => entry.number === row.diff.to);
            const createdAtMs =
              row.kind === 'unreflected' ? headMeta?.createdAtMs : row.revision.createdAtMs;
            const rowNumber = row.kind === 'unreflected' ? row.diff.to : row.revision.number;
            return (
              <li key={row.id} className={styles.item} data-selected={selected || undefined}>
                <button
                  type="button"
                  className={styles.rowButton}
                  aria-expanded={selected}
                  onClick={() => setSelectedRowId(selected ? null : row.id)}
                >
                  <span className={styles.rowTop}>
                    <span className={styles.rowTitle}>
                      <span className={styles.number}>#{rowNumber}</span>
                      <span className={styles.origin}>{historyRowOrigin(row)}</span>
                    </span>
                    <span className={styles.time}>{formatRevisionTime(createdAtMs ?? 0)}</span>
                  </span>
                  {row.kind !== 'unreflected' && row.isCurrent && (
                    <span className={styles.current}>Current</span>
                  )}
                </button>
                {selected && (
                  <div className={styles.details}>
                    {selectedRow?.diff.from === null ? (
                      <p className={styles.status}>Initial version</p>
                    ) : diff.error ? (
                      <p className={styles.error} role="alert">
                        {diff.error}
                      </p>
                    ) : diff.loading && !activeDiff ? (
                      <p className={styles.status}>Loading changes…</p>
                    ) : !activeDiff ? (
                      <p className={styles.status}>No changes</p>
                    ) : activeDiff.groups.length === 0 ? (
                      <p className={styles.status}>No musical changes.</p>
                    ) : (
                      <ul className={styles.changes} aria-label="Changes">
                        {activeDiff.groups.map((group, index) => (
                          <li
                            key={`${group.trackId ?? 'song'}:${group.range.startTick}:${index}`}
                            className={styles.change}
                          >
                            <span className={styles.changeSubject}>
                              {formatGroupSubject(group, activeDiff, session)}
                            </span>
                            <span className={styles.changeRange}>
                              {formatBarRange(group.range, session.arrangement.timebase, {
                                diffPpq: activeDiff.ppq,
                                songEndTick: sessionEndTick(session),
                              })}
                            </span>
                            <span className={styles.changeSummary}>
                              {formatGroupSummary(group, activeDiff, session)}
                            </span>
                          </li>
                        ))}
                      </ul>
                    )}
                    {(comparison || restoreRevision !== null) && (
                      <div className={styles.detailsActions}>
                        {comparison && (
                          <button
                            type="button"
                            className={styles.detailAction}
                            onClick={() => onCompare(comparison.a, comparison.b)}
                          >
                            Compare
                          </button>
                        )}
                        {restoreRevision !== null && (
                          <button
                            type="button"
                            className={styles.detailAction}
                            disabled={disabled || restoring}
                            onClick={() => {
                              void history.restore(restoreRevision).then((restored) => {
                                if (restored) setSelectedRowId(null);
                              });
                            }}
                          >
                            Restore
                          </button>
                        )}
                      </div>
                    )}
                  </div>
                )}
              </li>
            );
          })}
        </ul>
      )}
    </section>
  );
}
