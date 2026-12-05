import { useEffect, useMemo } from 'react';
import { useShallow } from 'zustand/react/shallow';
import { useSession } from '@/session/session-context';
import { historyDiffCacheKey } from '@/session/slices/history';
import { ChangeList } from './ChangeList';
import styles from './History.module.css';
import { buildRevisionRows } from './model/revision-rows';
import { RevisionList } from './RevisionList';

export function HistoryPanel() {
  const session = useSession((state) => state.project.boot!.canonical.session);
  const headNumber = useSession((state) => state.project.boot!.canonical.history.head.number);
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
    selectRow,
    toggleRun,
    selectGroup,
    restore,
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
      selectRow: state.history.selectRow,
      toggleRun: state.history.toggleRun,
      selectGroup: state.history.selectGroup,
      restore: state.history.restore,
    })),
  );

  useEffect(() => {
    if ((list === null || list.head !== headNumber) && !listLoading && !listError) {
      void refreshList();
    }
  }, [list, headNumber, listLoading, listError, refreshList]);

  const rows = useMemo(
    () => (list ? buildRevisionRows(list, expandedRuns) : []),
    [list, expandedRuns],
  );
  const selectedRow = useMemo(
    () => rows.find((row) => row.id === selectedRowId) ?? null,
    [rows, selectedRowId],
  );
  const activeDiff = useMemo(() => {
    if (!selectedRow || selectedRow.diff.fromNumber === null) return null;
    return diffCache[historyDiffCacheKey(selectedRow.diff.fromNumber, selectedRow.diff.to)] ?? null;
  }, [selectedRow, diffCache]);

  return (
    <div className={styles.panel} aria-label="History">
      <RevisionList
        rows={rows}
        selectedRowId={selectedRowId}
        loading={listLoading}
        error={listError}
        restoring={restoring}
        onSelectRow={selectRow}
        onToggleRun={toggleRun}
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
        onSelectGroup={selectGroup}
      />
    </div>
  );
}
