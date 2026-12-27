import { originLabel, type HistoryRow } from '@/model/revision-rows';

export interface VersionPair {
  readonly a: number;
  readonly b: number;
}

/** The version before a row's change and the version the change produced. */
export function compareRevisions(row: HistoryRow): VersionPair | null {
  const { fromNumber, to } = row.diff;
  if (fromNumber === null) return null;
  return { a: fromNumber, b: to };
}

export function historyRowOrigin(row: HistoryRow): string {
  return row.kind === 'unreflected' ? 'Not in score.yaml' : originLabel(row.origin);
}
