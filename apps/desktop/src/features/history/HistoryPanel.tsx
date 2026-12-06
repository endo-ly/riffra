import { useEffect, useMemo, useState } from 'react';
import { useShallow } from 'zustand/react/shallow';
import { rescaleTick } from '@/model/timebase';
import { tickToMusicalPosition } from '@/model/time-format';
import { useSession, useSessionContext } from '@/session/session-context';
import { resolveHistorySelection } from '@/session/slices/history';
import type { ChangeGroup, HistoryDiff, TickRange } from '@/model/generated';
import { ChangeList } from './ChangeList';
import { CompareBar } from './CompareBar';
import styles from './History.module.css';
import { RevisionList } from './RevisionList';

interface Comparison {
  /** Revision the diff compares from. */
  from: number;
  /** Range in the head revision's ticks. */
  range: TickRange;
}

function rangeInSessionTicks(group: ChangeGroup, diff: HistoryDiff, sessionPpq: number): TickRange {
  const startTick = Math.max(0, rescaleTick(group.range.startTick, diff.ppq, sessionPpq));
  const endTick = Math.max(startTick + 1, rescaleTick(group.range.endTick, diff.ppq, sessionPpq));
  return { startTick, endTick };
}

export function HistoryPanel() {
  const { api } = useSessionContext();
  const session = useSession((state) => state.project.boot!.canonical.session);
  const headNumber = useSession((state) => state.project.boot!.canonical.history.head.number);
  const unreflected = useSession((state) => state.project.boot!.canonical.history.unreflected);
  const commit = useSession((state) => state.commit);
  const seek = useSession((state) => state.transport.seek);
  const play = useSession((state) => state.transport.play);
  const audition = useSession((state) => state.history.audition);
  const [comparison, setComparison] = useState<Comparison | null>(null);
  const {
    list,
    listLoading,
    listError,
    expandedRuns,
    selectedRowId,
    selectedGroupIndex,
    diffCache,
    diffLoading,
    diffError,
    restoring,
    refreshList,
    ensureSelectedDiff,
    selectRow,
    toggleRun,
    selectGroup,
    restore,
    startAudition,
    stopAudition,
  } = useSession(
    useShallow((state) => ({
      list: state.history.list,
      listLoading: state.history.listLoading,
      listError: state.history.listError,
      expandedRuns: state.history.expandedRuns,
      selectedRowId: state.history.selectedRowId,
      selectedGroupIndex: state.history.selectedGroupIndex,
      diffCache: state.history.diffCache,
      diffLoading: state.history.diffLoading,
      diffError: state.history.diffError,
      restoring: state.history.restoring,
      refreshList: state.history.refreshList,
      ensureSelectedDiff: state.history.ensureSelectedDiff,
      selectRow: state.history.selectRow,
      toggleRun: state.history.toggleRun,
      selectGroup: state.history.selectGroup,
      restore: state.history.restore,
      startAudition: state.history.startAudition,
      stopAudition: state.history.stopAudition,
    })),
  );

  useEffect(() => {
    if ((list === null || list.head !== headNumber) && !listLoading && !listError) {
      void refreshList();
    }
  }, [list, headNumber, listLoading, listError, refreshList]);

  const { rows, selectedRow, activeDiff } = useMemo(
    () => resolveHistorySelection({ list, expandedRuns, selectedRowId, diffCache, unreflected }),
    [list, expandedRuns, selectedRowId, diffCache, unreflected],
  );

  useEffect(() => {
    if (
      selectedRow &&
      selectedRow.diff.fromNumber !== null &&
      !activeDiff &&
      !diffLoading &&
      !diffError
    ) {
      ensureSelectedDiff();
    }
  }, [selectedRow, activeDiff, diffLoading, diffError, ensureSelectedDiff]);

  // The range is given in the head revision's ticks, so a new head ends the comparison.
  useEffect(() => {
    setComparison(null);
  }, [headNumber]);

  const playCurrentRange = async ({ startTick, endTick }: TickRange) => {
    if (audition.state !== 'idle') await stopAudition();
    const start = tickToMusicalPosition(startTick, session.arrangement.timebase);
    const end = tickToMusicalPosition(endTick, session.arrangement.timebase);
    const updated = await commit(api.updateTimelineLoopRange(true, start, end));
    if (!updated) return;
    await seek(startTick);
    await play();
  };

  const listenToGroup = async (group: ChangeGroup, index: number) => {
    if (!activeDiff) return;
    selectGroup(index);
    setComparison(null);
    await playCurrentRange(
      rangeInSessionTicks(group, activeDiff, session.arrangement.timebase.ppq),
    );
  };

  const compareGroup = (group: ChangeGroup, index: number) => {
    if (!activeDiff) return;
    selectGroup(index);
    const range = rangeInSessionTicks(group, activeDiff, session.arrangement.timebase.ppq);
    setComparison({ from: activeDiff.from.number, range });
    void playCurrentRange(range);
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
          loading={listLoading}
          error={listError}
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
          loading={diffLoading}
          error={diffError}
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
