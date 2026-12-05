import { describe, expect, it } from 'vitest';
import type { HistoryList, RevisionMeta } from '@/model/generated';
import { buildRevisionRows } from '@/features/history/model/revision-rows';

function meta(number: number, origin: RevisionMeta['origin']): RevisionMeta {
  return {
    number,
    createdAtMs: 1_700_000_000_000 + number * 60_000,
    origin,
    action: 'edit',
  };
}

describe('buildRevisionRows', () => {
  it('collapses consecutive same-origin revisions newest-first and resolves (from, to) refs', () => {
    // Arrange
    const entries = [
      meta(1, 'person'),
      meta(2, 'person'),
      meta(3, 'scoreFile'),
      meta(4, 'agent'),
      meta(5, 'agent'),
      meta(6, 'agent'),
    ];
    const list: HistoryList = { entries, head: 6, scoreBase: entries[2] };

    // Act
    const rows = buildRevisionRows(list);

    // Assert
    expect(rows.map((row) => ({ id: row.id, kind: row.kind, count: row.runCount }))).toEqual([
      { id: 'run:4', kind: 'group', count: 3 },
      { id: 'rev:3', kind: 'single', count: 1 },
      { id: 'run:1', kind: 'group', count: 2 },
    ]);
    expect(rows[0]).toMatchObject({
      origin: 'agent',
      isCurrent: true,
      isScoreBase: false,
      restoreRevision: null,
      diff: { from: 3, to: 6, fromNumber: 3 },
    });
    expect(rows[1]).toMatchObject({
      origin: 'scoreFile',
      isCurrent: false,
      isScoreBase: true,
      restoreRevision: 3,
      diff: { from: 'previous', to: 3, fromNumber: 2 },
    });
    expect(rows[2]).toMatchObject({
      origin: 'person',
      isCurrent: false,
      restoreRevision: 2,
      diff: { from: null, to: 2, fromNumber: null },
    });
  });

  it('expands a collapsed run into individual rows with previous refs and null on the first revision', () => {
    // Arrange
    const entries = [meta(1, 'person'), meta(2, 'person'), meta(3, 'agent')];
    const list: HistoryList = { entries, head: 3, scoreBase: null };

    // Act
    const rows = buildRevisionRows(list, ['run:1']);

    // Assert
    expect(rows.map((row) => row.id)).toEqual(['rev:3', 'rev:2', 'rev:1']);
    expect(rows[1]).toMatchObject({
      kind: 'single',
      runKey: 'run:1',
      isRunStart: true,
      expanded: true,
      restoreRevision: 2,
      diff: { from: 'previous', to: 2, fromNumber: 1 },
    });
    expect(rows[2]).toMatchObject({
      kind: 'single',
      runKey: 'run:1',
      isRunStart: false,
      expanded: true,
      restoreRevision: 1,
      diff: { from: null, to: 1, fromNumber: null },
    });
  });
});
