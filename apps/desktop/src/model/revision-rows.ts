import type { HistoryList, Origin, RevisionMeta, RevisionRef } from '@/model/generated';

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
  if (entries.length === 0) return [];

  const expanded = expandedRuns instanceof Set ? expandedRuns : new Set(expandedRuns);
  const runs: { start: number; end: number }[] = [];

  for (let index = 0; index < entries.length; index++) {
    const previousRun = runs[runs.length - 1];
    if (previousRun && entries[previousRun.start].origin === entries[index].origin) {
      previousRun.end = index;
    } else {
      runs.push({ start: index, end: index });
    }
  }

  const rows: RevisionRow[] = [];
  for (let runIndex = runs.length - 1; runIndex >= 0; runIndex--) {
    const { start, end } = runs[runIndex];
    const runCount = end - start + 1;
    const runKey = runCount > 1 ? `run:${entries[start].number}` : null;
    const isExpanded = runKey !== null && expanded.has(runKey);

    if (runKey !== null && !isExpanded) {
      const revisions = entries.slice(start, end + 1).reverse();
      const latest = revisions[0];
      const earliest = revisions[revisions.length - 1];
      const fromNumber = start > 0 ? entries[start - 1].number : null;
      const isCurrent = revisions.some((entry) => entry.number === head);
      const isScoreBase =
        scoreBase !== null && revisions.some((entry) => entry.number === scoreBase.number);
      rows.push({
        id: runKey,
        kind: 'group',
        origin: latest.origin,
        runKey,
        runCount,
        isRunStart: true,
        expanded: false,
        revision: latest,
        earliestRevision: earliest,
        revisions,
        isCurrent,
        isScoreBase,
        restoreRevision: isCurrent ? null : latest.number,
        diff: {
          from: fromNumber,
          to: latest.number,
          fromNumber,
        },
      });
      continue;
    }

    for (let index = end; index >= start; index--) {
      const entry = entries[index];
      const fromNumber = index > 0 ? entries[index - 1].number : null;
      const isCurrent = entry.number === head;
      const isScoreBase = scoreBase !== null && entry.number === scoreBase.number;
      rows.push({
        id: `rev:${entry.number}`,
        kind: 'single',
        origin: entry.origin,
        runKey,
        runCount,
        isRunStart: runCount > 1 && index === end,
        expanded: runCount > 1,
        revision: entry,
        earliestRevision: entry,
        revisions: [entry],
        isCurrent,
        isScoreBase,
        restoreRevision: isCurrent ? null : entry.number,
        diff: {
          from: fromNumber !== null ? 'previous' : null,
          to: entry.number,
          fromNumber,
        },
      });
    }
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
