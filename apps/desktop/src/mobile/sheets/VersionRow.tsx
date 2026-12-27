import { useCallback, useEffect, useRef, useState } from 'react';
import { formatBarRange, formatGroupSubject, formatGroupSummary } from '@/model/change-label';
import { sessionEndTick } from '@/model/clip-time';
import type { HistoryDiff } from '@/model/generated';
import { originLabel, rangeInSessionTicks, type HistoryRow } from '@/model/revision-rows';
import {
  historyDiffTarget,
  useActiveSession,
  useMirror,
  useSessionActions,
  useSessionQuery,
} from '@/session';
import { InlineMessage } from '@/shared/ui/message/InlineMessage';
import { Spinner } from '@/shared/ui/Spinner';
import { useEditable } from '../hooks/useEditable';
import type { useLoadInTurn } from '../hooks/useLoadInTurn';
import type { useVersionComparison } from '../hooks/useVersionComparison';
import { formatVersionTime, versionTitle } from '../model/versions';
import styles from './sheets.module.css';

interface VersionRowProps {
  row: HistoryRow;
  open: boolean;
  /** Whether this row may read its changes from the Host now. */
  mayLoad: boolean;
  loading: Pick<ReturnType<typeof useLoadInTurn>, 'track' | 'markLoaded'>;
  comparison: ReturnType<typeof useVersionComparison>;
  onToggle: () => void;
  onRestored: () => void;
}

export function VersionRow({
  row,
  open,
  mayLoad,
  loading: { track, markLoaded },
  comparison,
  onToggle,
  onRestored,
}: VersionRowProps) {
  const session = useActiveSession((active) => active.session);
  const target = historyDiffTarget(row);
  const diff = useSessionQuery(target, { enabled: open || mayLoad });
  const rowRef = useRef<HTMLLIElement>(null);
  const ref = useCallback(
    (element: HTMLLIElement) => {
      rowRef.current = element;
      return track(element, row.id);
    },
    [row.id, track],
  );
  useEffect(() => {
    if (open) rowRef.current?.scrollIntoView({ block: 'nearest' });
  }, [open, diff.loading]);
  const settled = target === null || diff.data !== null || diff.error !== null;
  useEffect(() => {
    if (settled) markLoaded(row.id);
  }, [markLoaded, row.id, settled]);
  const isCurrent = row.kind !== 'unreflected' && row.isCurrent;
  return (
    <li ref={ref} className={styles.version} data-open={open || undefined}>
      <button
        type="button"
        className={styles.versionButton}
        aria-expanded={open}
        onClick={onToggle}
      >
        <span className={styles.versionNumber}>#{row.diff.to}</span>
        <span className={styles.versionTitle}>{versionTitle(row, diff.data, session)}</span>
        <span className={styles.versionTime} data-current={isCurrent || undefined}>
          {isCurrent
            ? 'Current'
            : row.kind !== 'unreflected' && formatVersionTime(row.revision.createdAtMs, new Date())}
        </span>
      </button>
      {open && (
        <VersionDetails
          row={row}
          diff={diff.data}
          error={diff.error}
          loading={diff.loading}
          comparison={comparison}
          onRestored={onRestored}
        />
      )}
    </li>
  );
}

interface VersionDetailsProps extends Pick<VersionRowProps, 'row' | 'comparison' | 'onRestored'> {
  diff: HistoryDiff | null;
  error: string | null;
  loading: boolean;
}

function VersionDetails({
  row,
  diff,
  error,
  loading,
  comparison,
  onRestored,
}: VersionDetailsProps) {
  const session = useActiveSession((active) => active.session);
  const restoring = useMirror((mirror) => mirror.historyRestoring);
  const { restore } = useSessionActions().history;
  const editable = useEditable();
  const [groupIndex, setGroupIndex] = useState(0);
  const { timebase } = session.arrangement;
  const group = diff?.groups[groupIndex];
  const barRange = (range: HistoryDiff['groups'][number]['range']) =>
    formatBarRange(range, timebase, {
      diffPpq: diff?.ppq,
      songEndTick: sessionEndTick(session),
    });
  const restoreRevision = row.kind === 'unreflected' ? null : row.restoreRevision;

  if (error) return <InlineMessage tone="danger">{error}</InlineMessage>;
  if (loading)
    return (
      <p className={styles.status}>
        <Spinner /> Loading…
      </p>
    );
  return (
    <div>
      <div className={styles.actions}>
        {diff && group && row.diff.fromNumber !== null && (
          <CompareButtons
            before={row.diff.fromNumber}
            after={row.diff.to}
            change={{
              key: `${row.id}:${groupIndex}`,
              range: rangeInSessionTicks(group, diff, timebase.ppq),
            }}
            comparison={comparison}
          />
        )}
        {restoreRevision !== null && (
          <button
            type="button"
            disabled={!editable || restoring}
            onClick={() =>
              void restore(restoreRevision).then((restored) => {
                if (restored) onRestored();
              })
            }
          >
            {restoring ? 'Restoring…' : 'Restore'}
          </button>
        )}
      </div>
      {diff && diff.groups.length > 1 ? (
        <ul className={styles.changes} aria-label="Changes">
          {diff.groups.map((item, index) => (
            <li key={index}>
              <button
                type="button"
                aria-pressed={index === groupIndex}
                onClick={() => setGroupIndex(index)}
              >
                <strong>{formatGroupSubject(item, diff, session)}</strong>
                <span>{formatGroupSummary(item, diff, session)}</span>
                <small>{barRange(item.range)}</small>
              </button>
            </li>
          ))}
        </ul>
      ) : (
        <p className={styles.versionNote}>
          {[row.kind !== 'unreflected' && originLabel(row.origin), group && barRange(group.range)]
            .filter(Boolean)
            .join(' · ')}
        </p>
      )}
    </div>
  );
}

interface CompareButtonsProps {
  before: number;
  after: number;
  change: Parameters<VersionRowProps['comparison']['listen']>[0];
  comparison: VersionRowProps['comparison'];
}

function CompareButtons({ before, after, change, comparison }: CompareButtonsProps) {
  const editable = useEditable();
  return [
    { label: 'Before', revision: before },
    { label: 'After', revision: after },
  ].map(({ label, revision }) => (
    <button
      key={label}
      type="button"
      data-tone="accent"
      aria-pressed={comparison.isChosen(change.key, revision)}
      disabled={!editable}
      onClick={() => void comparison.listen(change, revision)}
    >
      {comparison.isPreparing(revision) ? 'Preparing…' : label}
    </button>
  ));
}
