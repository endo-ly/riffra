import {
  buildHistoryRows,
  UNREFLECTED_ROW_ID,
  type HistoryRow,
} from '@/features/history/model/revision-rows';
import type { AuditionStatus, HistoryDiff, HistoryList, TickRange } from '@/model/generated';
import type { NativeApi } from '@/native/native-api';
import type { SessionCommit } from '@/session/commit';
import { errorText } from '@/shared/errors';
import { notify } from '@/shared/notify';

export interface HistorySliceData {
  list: HistoryList | null;
  listLoading: boolean;
  listError: string | null;
  expandedRuns: string[];
  selectedRowId: string | null;
  selectedGroupIndex: number | null;
  diffCache: Record<string, HistoryDiff>;
  diffLoading: boolean;
  diffError: string | null;
  restoring: boolean;
  hasUnreadRevisions: boolean;
  /** The revision the Host plays instead of the head, or none. */
  audition: AuditionStatus;
}

export interface HistorySlice extends HistorySliceData {
  refreshList(options?: { loadDiff?: boolean }): Promise<void>;
  ensureSelectedDiff(): void;
  selectRow(rowId: string): void;
  /** Selects the changes in the head that the linked Score file does not have. */
  selectUnreflected(): void;
  toggleRun(runKey: string): void;
  selectGroup(index: number | null): void;
  /** Auditions a revision's range; a rejected start is reported as a toast. */
  startAudition(revision: number, range: TickRange): Promise<void>;
  /** Ends the audition and returns playback to the head revision. */
  stopAudition(): Promise<void>;
  /** Takes the audition state the Host reports. */
  acceptAudition(status: AuditionStatus): void;
  restore(revision: number): Promise<boolean>;
  reset(): void;
}

export function initialHistoryData(): HistorySliceData {
  return {
    list: null,
    listLoading: false,
    listError: null,
    expandedRuns: [],
    selectedRowId: null,
    selectedGroupIndex: null,
    diffCache: {},
    diffLoading: false,
    diffError: null,
    restoring: false,
    hasUnreadRevisions: false,
    audition: { state: 'idle' },
  };
}

function historyDiffCacheKey(fromNumber: number, toNumber: number): string {
  return `${fromNumber}:${toNumber}`;
}

export function resolveHistorySelection(
  history: Pick<HistorySliceData, 'list' | 'expandedRuns' | 'selectedRowId' | 'diffCache'> & {
    unreflected: boolean;
  },
): {
  rows: HistoryRow[];
  selectedRow: HistoryRow | null;
  activeDiff: HistoryDiff | null;
} {
  const rows = history.list
    ? buildHistoryRows(history.list, {
        expandedRuns: history.expandedRuns,
        unreflected: history.unreflected,
      })
    : [];
  const selectedRow = rows.find((row) => row.id === history.selectedRowId) ?? null;
  const activeDiff =
    selectedRow && selectedRow.diff.fromNumber !== null
      ? (history.diffCache[historyDiffCacheKey(selectedRow.diff.fromNumber, selectedRow.diff.to)] ??
        null)
      : null;
  return { rows, selectedRow, activeDiff };
}

export function createHistorySlice(
  api: NativeApi,
  get: () => HistorySlice,
  update: (patch: Partial<HistorySliceData>) => void,
  commit: SessionCommit,
  scopeGeneration: () => number,
  isUnreflected: () => boolean,
): HistorySlice {
  let listRequest = 0;
  let diffRequest = 0;

  const rowsFor = (list: HistoryList, expandedRuns: string[]) =>
    buildHistoryRows(list, { expandedRuns, unreflected: isUnreflected() });

  const ensureDiffForRow = (row: HistoryRow | undefined) => {
    if (!row || row.diff.from === null || row.diff.fromNumber === null) {
      diffRequest += 1;
      const state = get();
      if (state.diffLoading || state.diffError !== null) {
        update({ diffLoading: false, diffError: null });
      }
      return;
    }

    const key = historyDiffCacheKey(row.diff.fromNumber, row.diff.to);
    if (get().diffCache[key]) {
      diffRequest += 1;
      const state = get();
      if (state.diffLoading || state.diffError !== null) {
        update({ diffLoading: false, diffError: null });
      }
      return;
    }

    const generation = scopeGeneration();
    const serial = ++diffRequest;
    update({ diffLoading: true, diffError: null });

    void api
      .diffHistory({ from: row.diff.from, to: row.diff.to })
      .then((diff) => {
        if (scopeGeneration() !== generation) return;
        const current = get();
        update({
          diffCache: { ...current.diffCache, [key]: diff },
          ...(serial === diffRequest ? { diffLoading: false, diffError: null } : {}),
        });
      })
      .catch((error: unknown) => {
        if (scopeGeneration() !== generation || serial !== diffRequest) return;
        update({ diffLoading: false, diffError: errorText(error) });
      });
  };

  return {
    ...initialHistoryData(),
    reset() {
      listRequest += 1;
      diffRequest += 1;
      update(initialHistoryData());
    },
    async refreshList(options) {
      const generation = scopeGeneration();
      const serial = ++listRequest;
      update({ listLoading: true, listError: null });
      try {
        const nextList = await api.listHistory();
        if (scopeGeneration() !== generation || serial !== listRequest) return;
        const state = get();
        const previousRows = state.list ? rowsFor(state.list, state.expandedRuns) : [];
        const previousRow = previousRows.find((row) => row.id === state.selectedRowId);
        const previousHeadRowId =
          previousRows.find((row) => row.kind !== 'unreflected')?.id ?? null;
        const nextRows = rowsFor(nextList, state.expandedRuns);

        let nextSelectedRowId: string | null = null;
        if (state.selectedRowId === null || state.selectedRowId === previousHeadRowId) {
          nextSelectedRowId = nextRows[0]?.id ?? null;
        } else {
          const exact = nextRows.find((row) => row.id === state.selectedRowId);
          const containing =
            previousRow && previousRow.kind !== 'unreflected'
              ? nextRows.find(
                  (row) =>
                    row.kind !== 'unreflected' &&
                    row.revisions.some((rev) => rev.number === previousRow.revision.number),
                )
              : undefined;
          nextSelectedRowId = (exact ?? containing ?? nextRows[0])?.id ?? null;
        }

        const selectedRow = nextRows.find((row) => row.id === nextSelectedRowId);
        const diffChanged =
          previousRow?.diff.fromNumber !== selectedRow?.diff.fromNumber ||
          previousRow?.diff.to !== selectedRow?.diff.to;

        update({
          list: nextList,
          listLoading: false,
          listError: null,
          selectedRowId: nextSelectedRowId,
          ...(diffChanged ? { selectedGroupIndex: null } : {}),
        });
        if (options?.loadDiff !== false) {
          ensureDiffForRow(selectedRow);
        }
      } catch (error: unknown) {
        if (scopeGeneration() !== generation || serial !== listRequest) return;
        update({ listLoading: false, listError: errorText(error) });
      }
    },
    ensureSelectedDiff() {
      const state = get();
      if (!state.list || state.selectedRowId === null) return;
      const rows = rowsFor(state.list, state.expandedRuns);
      ensureDiffForRow(rows.find((row) => row.id === state.selectedRowId));
    },
    selectRow(rowId) {
      const state = get();
      if (state.selectedRowId === rowId) return;
      const rows = state.list ? rowsFor(state.list, state.expandedRuns) : [];
      const row = rows.find((item) => item.id === rowId);
      update({ selectedRowId: rowId, selectedGroupIndex: null, diffError: null });
      ensureDiffForRow(row);
    },
    selectUnreflected() {
      get().selectRow(UNREFLECTED_ROW_ID);
    },
    toggleRun(runKey) {
      const state = get();
      if (!state.list) return;
      const previousRows = rowsFor(state.list, state.expandedRuns);
      const isExpanded = state.expandedRuns.includes(runKey);
      const nextExpandedRuns = isExpanded
        ? state.expandedRuns.filter((key) => key !== runKey)
        : [...state.expandedRuns, runKey];
      const nextRows = rowsFor(state.list, nextExpandedRuns);

      let nextSelectedRowId = state.selectedRowId;
      if (!isExpanded && state.selectedRowId === runKey) {
        nextSelectedRowId =
          nextRows.find((row) => row.kind !== 'unreflected' && row.runKey === runKey)?.id ??
          state.selectedRowId;
      } else if (isExpanded) {
        const previousRow = previousRows.find((row) => row.id === state.selectedRowId);
        if (previousRow && previousRow.kind !== 'unreflected' && previousRow.runKey === runKey) {
          nextSelectedRowId = runKey;
        }
      }

      const selectionChanged = nextSelectedRowId !== state.selectedRowId;
      update({
        expandedRuns: nextExpandedRuns,
        selectedRowId: nextSelectedRowId,
        ...(selectionChanged ? { selectedGroupIndex: null } : {}),
      });
      ensureDiffForRow(nextRows.find((row) => row.id === nextSelectedRowId));
    },
    selectGroup(index) {
      update({ selectedGroupIndex: index });
    },
    async startAudition(revision, range) {
      const generation = scopeGeneration();
      try {
        const status = await api.startAudition({ revision, range });
        if (scopeGeneration() === generation) update({ audition: status });
      } catch (error) {
        if (scopeGeneration() === generation) notify.error('Audition failed', { cause: error });
      }
    },
    async stopAudition() {
      const generation = scopeGeneration();
      try {
        const status = await api.stopAudition();
        if (scopeGeneration() === generation) update({ audition: status });
      } catch (error) {
        if (scopeGeneration() === generation)
          notify.error('Could not stop the audition', { cause: error });
      }
    },
    acceptAudition(status) {
      update({ audition: status });
    },
    async restore(revision) {
      if (get().restoring) return false;
      const generation = scopeGeneration();
      update({ restoring: true });
      try {
        const result = await commit(api.restoreHistory(revision));
        if (scopeGeneration() !== generation) return false;
        if (result) {
          update({ selectedRowId: null, selectedGroupIndex: null });
          await get().refreshList();
          return true;
        }
        return false;
      } finally {
        if (scopeGeneration() === generation) update({ restoring: false });
      }
    },
  };
}
