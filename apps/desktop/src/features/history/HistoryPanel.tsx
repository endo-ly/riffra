import { useMemo, useState } from 'react';
import {
  historyDiffTarget,
  useActiveSession,
  useMirror,
  useSessionActions,
  useSessionQuery,
  useView,
} from '@/session';
import { rangeInSessionTicks, resolveHistorySelection } from '@/model/revision-rows';
import type { ChangeGroup, TickRange } from '@/model/generated';
import { ChangeList } from './ChangeList';
import { CompareBar } from './CompareBar';
import styles from './History.module.css';
import { RevisionList } from './RevisionList';

interface Comparison {
  /** Head revision the range was measured in. */
  head: number;
  /** Revision the diff compares from. */
  from: number;
  /** Range in the head revision's ticks. */
  range: TickRange;
}

export function HistoryPanel() {
  const { session, canonical } = useActiveSession();
  const headNumber = canonical.history.head.number;
  const { unreflected } = canonical.history;
  const { history } = useSessionActions();
  const { selectRow, toggleRun, selectGroup, restore, startAudition, stopAudition, playRange } =
    history;
  const audition = useMirror((mirror) => mirror.audition);
  const restoring = useMirror((mirror) => mirror.historyRestoring);
  const { expandedRuns, selectedRowId, selectedGroupIndex } = useView((view) => view.historyUi);
  const list = useSessionQuery('historyList');
  const { rows, selectedRow } = useMemo(
    () => resolveHistorySelection(list.data, { expandedRuns, selectedRowId, unreflected }),
    [list.data, expandedRuns, selectedRowId, unreflected],
  );
  const diff = useSessionQuery(historyDiffTarget(selectedRow));
  const activeDiff = diff.data;
  // The range is given in the head revision's ticks, so a new head ends the comparison.
  const [storedComparison, setComparison] = useState<Comparison | null>(null);
  const comparison = storedComparison?.head === headNumber ? storedComparison : null;

  const listenToGroup = async (group: ChangeGroup, index: number) => {
    if (!activeDiff) return;
    selectGroup(index);
    setComparison(null);
    await playRange(rangeInSessionTicks(group, activeDiff, session.arrangement.timebase.ppq));
  };

  const compareGroup = (group: ChangeGroup, index: number) => {
    if (!activeDiff) return;
    selectGroup(index);
    const range = rangeInSessionTicks(group, activeDiff, session.arrangement.timebase.ppq);
    setComparison({ head: headNumber, from: activeDiff.from.number, range });
    void playRange(range);
  };

  return (
    <div className={styles.screen}>
      {comparison && (
        <CompareBar
          from={comparison.from}
          audition={audition}
          onBefore={() => void startAudition(comparison.from, comparison.range)}
          onNow={() => void stopAudition()}
        />
      )}
      <div className={styles.panel} aria-label="History">
        <RevisionList
          rows={rows}
          selectedRowId={selectedRowId}
          loading={list.loading}
          error={list.error}
          restoring={restoring}
          onSelectRow={(rowId) => {
            setComparison(null);
            selectRow(rowId);
          }}
          onToggleRun={(runKey) => {
            setComparison(null);
            toggleRun(runKey);
          }}
          onRestore={(revision) => {
            void restore(revision);
          }}
        />
        <ChangeList
          selectedRow={selectedRow}
          diff={activeDiff}
          session={session}
          loading={diff.loading}
          error={diff.error}
          selectedGroupIndex={selectedGroupIndex}
          onSelectGroup={(index) => {
            setComparison(null);
            selectGroup(index);
          }}
          onListen={(group, index) => {
            void listenToGroup(group, index);
          }}
          onCompare={compareGroup}
        />
      </div>
    </div>
  );
}
