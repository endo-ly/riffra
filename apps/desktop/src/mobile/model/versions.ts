import { formatGroupSubject, formatGroupSummary } from '@/model/change-label';
import type { CreativeSession, HistoryDiff, HistoryList } from '@/model/generated';
import { buildHistoryRows, originLabel, type HistoryRow } from '@/model/revision-rows';

/** One row for every version, newest first. */
export function versionRows(list: HistoryList, unreflected: boolean): HistoryRow[] {
  const expandedRuns = buildHistoryRows(list).flatMap((row) =>
    row.kind !== 'unreflected' && row.runKey !== null ? [row.runKey] : [],
  );
  return buildHistoryRows(list, { expandedRuns, unreflected });
}

/** What a version changed, in one line; its origin until the changes are known. */
export function versionTitle(
  row: HistoryRow,
  diff: HistoryDiff | null,
  session: CreativeSession,
): string {
  if (row.kind === 'unreflected') return 'Not in score.yaml';
  if (row.diff.from === null) return 'First version';
  if (!diff) return originLabel(row.origin);
  const [first] = diff.groups;
  if (!first) return 'No musical changes';
  const subject = formatGroupSubject(first, diff, session);
  const summary = formatGroupSummary(first, diff, session);
  const more = diff.groups.length - 1;
  return more > 0 ? `${subject}: ${summary}, +${more} more` : `${subject}: ${summary}`;
}

/** The time of day, or the date for a version made before today. */
export function formatVersionTime(createdAtMs: number, now: Date): string {
  const created = new Date(createdAtMs);
  return created.toDateString() === now.toDateString()
    ? created.toLocaleTimeString(undefined, { hour: '2-digit', minute: '2-digit', hour12: false })
    : created.toLocaleDateString(undefined, { month: 'short', day: 'numeric' });
}
