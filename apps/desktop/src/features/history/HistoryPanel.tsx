import { useMemo, useState } from 'react';
import { rescaleTick } from '@/model/timebase';
import { tickToMusicalPosition } from '@/model/time-format';
import {
  historyDiffTarget,
  useActiveSession,
  useMirror,
  useSessionActions,
  useSessionApi,
  useSessionCommand,
  useSessionQuery,
  useView,
} from '@/session';
import { resolveHistorySelection } from '@/model/revision-rows';
import type { ChangeGroup, HistoryDiff, TickRange } from '@/model/generated';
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

function rangeInSessionTicks(group: ChangeGroup, diff: HistoryDiff, sessionPpq: number): TickRange {
  const startTick = Math.max(0, rescaleTick(group.range.startTick, diff.ppq, sessionPpq));
  const endTick = Math.max(startTick + 1, rescaleTick(group.range.endTick, diff.ppq, sessionPpq));
  return { startTick, endTick };
}

export function HistoryPanel() {
  const api = useSessionApi();
  const { session, canonical } = useActiveSession();
  const headNumber = canonical.history.head.number;
  const { unreflected } = canonical.history;
  const commit = useSessionCommand();
  const { history, transport } = useSessionActions();
  const { seek, play } = transport;
  const { selectRow, toggleRun, selectGroup, restore, startAudition, stopAudition } = history;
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
    setComparison({ head: headNumber, from: activeDiff.from.number, range });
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
