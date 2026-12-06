import { sessionEndTick } from '@/model/clip-time';
import type { ChangeGroup, CreativeSession, HistoryDiff } from '@/model/generated';
import { Icon } from '@/shared/ui/Icon';
import controls from '@/shared/ui/controls.module.css';
import { InlineMessage } from '@/shared/ui/message/InlineMessage';
import styles from './History.module.css';
import { formatBarRange, formatGroupSubject, formatGroupSummary } from './model/change-label';
import type { HistoryRow } from './model/revision-rows';

interface ChangeListProps {
  selectedRow: HistoryRow | null;
  diff: HistoryDiff | null;
  session: CreativeSession;
  loading: boolean;
  error: string | null;
  selectedGroupIndex: number | null;
  onSelectGroup: (index: number | null) => void;
  onListen: (group: ChangeGroup, index: number) => void;
  onCompare: (group: ChangeGroup, index: number) => void;
}

export function ChangeList({
  selectedRow,
  diff,
  session,
  loading,
  error,
  selectedGroupIndex,
  onSelectGroup,
  onListen,
  onCompare,
}: ChangeListProps) {
  const songEndTick = sessionEndTick(session);

  return (
    <section className={styles.changesPane} aria-label="Changes">
      <header className={styles.paneHeader}>
        <h3 className={styles.paneTitle}>Changes</h3>
        {diff && (
          <span className={styles.rangeHeader}>
            #{diff.from.number} → #{diff.to.number}
          </span>
        )}
      </header>
      {error ? (
        <div className={styles.empty}>
          <InlineMessage tone="danger">{error}</InlineMessage>
        </div>
      ) : !selectedRow ? (
        <div className={styles.empty}>
          <p className={controls.placeholder}>Select a version to inspect its changes.</p>
        </div>
      ) : selectedRow.diff.from === null ? (
        <div className={styles.empty}>
          <p className={controls.placeholder}>Initial version — no earlier version to compare.</p>
        </div>
      ) : !diff ? (
        <div className={styles.empty}>
          <p className={controls.placeholder}>
            {loading ? 'Loading changes…' : 'No comparison available.'}
          </p>
        </div>
      ) : diff.groups.length === 0 ? (
        <div className={styles.empty}>
          <p className={controls.placeholder}>No musical changes.</p>
        </div>
      ) : (
        <ul className={styles.list} aria-label="Change list">
          {diff.groups.map((group, index) => {
            const selected = selectedGroupIndex === index;
            const subject = formatGroupSubject(group, diff, session);
            const barRange = formatBarRange(group.range, session.arrangement.timebase, {
              diffPpq: diff.ppq,
              songEndTick,
            });
            const summary = formatGroupSummary(group, diff, session);
            return (
              <li
                key={`${group.trackId ?? 'song'}:${group.range.startTick}:${index}`}
                className={styles.changeItem}
                data-selected={selected || undefined}
              >
                <button
                  type="button"
                  className={styles.changeButton}
                  aria-pressed={selected}
                  onClick={() => onSelectGroup(selected ? null : index)}
                >
                  <span className={styles.changeSubject}>{subject}</span>
                  <span className={styles.changeRange}>{barRange}</span>
                  <span className={styles.changeSummary}>{summary}</span>
                </button>
                <button
                  type="button"
                  className={`${controls.smallButton} ${styles.rowAction}`}
                  title={`Listen to ${subject} (${barRange})`}
                  onClick={() => onListen(group, index)}
                >
                  <Icon name="play" />
                  <span>Listen</span>
                </button>
                <button
                  type="button"
                  className={`${controls.smallButton} ${styles.rowAction}`}
                  title={`Compare ${subject} (${barRange}) with the previous version`}
                  onClick={() => onCompare(group, index)}
                >
                  Compare
                </button>
              </li>
            );
          })}
        </ul>
      )}
    </section>
  );
}
