import type {
  ChangeGroup,
  HistoryDiff,
  HistoryList,
  Origin,
  RevisionMeta,
  RevisionRef,
  TickRange,
} from '@/model/generated';
import { rescaleTick } from './timebase';

/** The range of a change group in the Session's ticks. */
export function rangeInSessionTicks(
  group: ChangeGroup,
  diff: HistoryDiff,
  sessionPpq: number,
): TickRange {
  const startTick = Math.max(0, rescaleTick(group.range.startTick, diff.ppq, sessionPpq));
  const endTick = Math.max(startTick + 1, rescaleTick(group.range.endTick, diff.ppq, sessionPpq));
  return { startTick, endTick };
}

/** The row of changes in the head that the linked Score file does not have. */
export const UNREFLECTED_ROW_ID = 'unreflected';

export interface RevisionRow {
  /** `rev:<number>` for single rows, `run:<earliestNumber>` for collapsed runs. */
  id: string;
  kind: 'single' | 'group';
  origin: Origin;
  runKey: string | null;
  runCount: number;
  isRunStart: boolean;
  expanded: boolean;
  revision: RevisionMeta;
  earliestRevision: RevisionMeta;
  revisions: RevisionMeta[];
  isCurrent: boolean;
  isScoreBase: boolean;
  /** Target revision to restore, or `null` when this row contains the current head. */
  restoreRevision: number | null;
  diff: {
    from: RevisionRef | null;
    to: number;
    fromNumber: number | null;
  };
}

/** Row of changes rather than a revision, so it has no revision fields. */
export interface UnreflectedRow {
  id: string;
  kind: 'unreflected';
  diff: {
    from: RevisionRef;
    to: number;
    fromNumber: number;
  };
}

export type HistoryRow = RevisionRow | UnreflectedRow;

const ORIGIN_LABELS: Record<Origin, string> = {
  person: 'You',
  agent: 'Agent',
  scoreFile: 'score.yaml',
};

export function originLabel(origin: Origin): string {
  return ORIGIN_LABELS[origin];
}

interface HistoryRowsOptions {
  expandedRuns?: Iterable<string>;
  /** Whether the head has changes the linked Score file does not have. */
  unreflected?: boolean;
}

/**
 * Builds newest-first rows from `HistoryList`, collapsing consecutive revisions
 * with the same `origin` unless their run key is present in `expandedRuns`.
 */
export function buildRevisionRows(
  list: HistoryList,
  expandedRuns: Iterable<string> = [],
): RevisionRow[] {
  const { entries, head, scoreBase } = list;
  const expanded = expandedRuns instanceof Set ? expandedRuns : new Set(expandedRuns);
  const runs: { start: number; earliest: RevisionMeta; revisions: RevisionMeta[] }[] = [];

  entries.forEach((entry, index) => {
    const previousRun = runs.at(-1);
    if (previousRun && previousRun.earliest.origin === entry.origin) {
      previousRun.revisions.unshift(entry);
    } else {
      runs.push({ start: index, earliest: entry, revisions: [entry] });
    }
  });

  const rows: RevisionRow[] = [];
  for (const { start, earliest, revisions } of runs.reverse()) {
    const runCount = revisions.length;
    const runKey = runCount > 1 ? `run:${earliest.number}` : null;
    const isExpanded = runKey !== null && expanded.has(runKey);

    revisions.forEach((entry, offset) => {
      if (runKey !== null && !isExpanded) {
        if (offset > 0) return;
        const fromNumber = entries[start - 1]?.number ?? null;
        const isCurrent = revisions.some((revision) => revision.number === head);
        rows.push({
          id: runKey,
          kind: 'group',
          origin: entry.origin,
          runKey,
          runCount,
          isRunStart: true,
          expanded: false,
          revision: entry,
          earliestRevision: earliest,
          revisions,
          isCurrent,
          isScoreBase:
            scoreBase !== null &&
            revisions.some((revision) => revision.number === scoreBase.number),
          restoreRevision: isCurrent ? null : entry.number,
          diff: { from: fromNumber, to: entry.number, fromNumber },
        });
        return;
      }
      const fromNumber = entries[start + runCount - 2 - offset]?.number ?? null;
      const isCurrent = entry.number === head;
      rows.push({
        id: `rev:${entry.number}`,
        kind: 'single',
        origin: entry.origin,
        runKey,
        runCount,
        isRunStart: runCount > 1 && offset === 0,
        expanded: runCount > 1,
        revision: entry,
        earliestRevision: entry,
        revisions: [entry],
        isCurrent,
        isScoreBase: scoreBase !== null && entry.number === scoreBase.number,
        restoreRevision: isCurrent ? null : entry.number,
        diff: {
          from: fromNumber !== null ? 'previous' : null,
          to: entry.number,
          fromNumber,
        },
      });
    });
  }

  return rows;
}

/** Builds the rows the History list shows, with the changes not in score.yaml first. */
export function buildHistoryRows(
  list: HistoryList,
  { expandedRuns = [], unreflected = false }: HistoryRowsOptions = {},
): HistoryRow[] {
  const rows: HistoryRow[] = buildRevisionRows(list, expandedRuns);
  if (!unreflected || list.scoreBase === null) return rows;
  rows.unshift({
    id: UNREFLECTED_ROW_ID,
    kind: 'unreflected',
    diff: { from: 'scoreBase', to: list.head, fromNumber: list.scoreBase.number },
  });
  return rows;
}

/** The rows of a History list and the selected one among them. */
export function resolveHistorySelection(
  list: HistoryList | null,
  {
    expandedRuns,
    unreflected,
    selectedRowId,
  }: HistoryRowsOptions & { selectedRowId: string | null },
): { rows: HistoryRow[]; selectedRow: HistoryRow | null } {
  const rows = list ? buildHistoryRows(list, { expandedRuns, unreflected }) : [];
  return { rows, selectedRow: rows.find((row) => row.id === selectedRowId) ?? null };
}
