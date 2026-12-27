import { useMemo, useState } from 'react';
import { useActiveSession, useSessionQuery } from '@/session';
import { InlineMessage } from '@/shared/ui/message/InlineMessage';
import { Spinner } from '@/shared/ui/Spinner';
import { useLoadInTurn } from '../hooks/useLoadInTurn';
import { useVersionComparison } from '../hooks/useVersionComparison';
import { versionRows } from '../model/versions';
import styles from './sheets.module.css';
import { VersionRow } from './VersionRow';

/** Every version of the song; an opened one can be compared by ear and restored. */
export function HistorySheet() {
  const unreflected = useActiveSession((active) => active.canonical.history.unreflected);
  const list = useSessionQuery('historyList', { keepPrevious: true });
  const rows = useMemo(
    () => (list.data ? versionRows(list.data, unreflected) : []),
    [list.data, unreflected],
  );
  const { track, markLoaded, mayLoad } = useLoadInTurn(
    useMemo(() => rows.map((row) => row.id), [rows]),
  );
  const loading = useMemo(() => ({ track, markLoaded }), [markLoaded, track]);
  const comparison = useVersionComparison();
  const [openId, setOpenId] = useState<string | null>(null);

  if (list.error) return <InlineMessage tone="danger">{list.error}</InlineMessage>;
  if (!list.data)
    return (
      <p className={styles.status}>
        <Spinner /> Loading…
      </p>
    );
  return (
    <ul className={styles.versions} aria-label="Versions">
      {rows.map((row) => (
        <VersionRow
          key={row.id}
          row={row}
          open={row.id === openId}
          mayLoad={mayLoad(row.id)}
          loading={loading}
          comparison={comparison}
          onToggle={() => setOpenId(row.id === openId ? null : row.id)}
          onRestored={() => setOpenId(null)}
        />
      ))}
    </ul>
  );
}
