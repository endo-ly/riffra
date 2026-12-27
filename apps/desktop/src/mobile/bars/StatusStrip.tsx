import { useEffect, useState } from 'react';
import { selectHostReady, selectWorkspaceWaiting, useMirror, useSessionActions } from '@/session';
import { Spinner } from '@/shared/ui/Spinner';
import styles from './StatusStrip.module.css';

/** A load shorter than this passes without a message. */
const LOADING_REVEAL_MS = 500;

/** What keeps the song from being heard or edited as usual, under the top bar. */
export function StatusStrip() {
  const connected = useMirror(selectHostReady);
  const auditioning = useMirror((mirror) => mirror.audition.state !== 'idle');
  const waiting = useMirror(selectWorkspaceWaiting);

  if (!connected) return <Working label="Reconnecting…" />;
  if (auditioning) return <AuditionStrip />;
  return waiting ? <LoadingStrip /> : null;
}

function Working({ label }: { label: string }) {
  return (
    <div className={styles.strip} role="status">
      <Spinner />
      <span>{label}</span>
    </div>
  );
}

function LoadingStrip() {
  const [revealed, setRevealed] = useState(false);
  useEffect(() => {
    const timer = window.setTimeout(() => setRevealed(true), LOADING_REVEAL_MS);
    return () => window.clearTimeout(timer);
  }, []);
  return revealed ? <Working label="Loading…" /> : null;
}

function AuditionStrip() {
  const audition = useMirror((mirror) => mirror.audition);
  const { stopAudition } = useSessionActions().history;
  return (
    <div className={styles.strip} role="status">
      {audition.state === 'preparing' && <Spinner />}
      <span>
        {audition.state === 'preparing' ? 'Preparing' : 'Playing'} version #{audition.revision}
        {audition.state === 'preparing' && '…'}
      </span>
      <button type="button" onClick={() => void stopAudition()}>
        Back to current
      </button>
    </div>
  );
}
