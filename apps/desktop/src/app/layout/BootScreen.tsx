import type { ReactNode } from 'react';
import shellStyles from '@/app/AppShell.module.css';
import styles from './BootScreen.module.css';
import { InlineMessage } from '@/shared/ui/message/InlineMessage';

interface BootScreenProps {
  selector: ReactNode;
  connected: boolean;
  connecting: boolean;
  reason: string | null;
  error: string | null;
  loading: boolean;
  onRetry: () => Promise<void>;
  onReconnect: () => Promise<unknown>;
}

export function BootScreen({
  selector,
  connected,
  connecting,
  reason,
  error,
  loading,
  onRetry,
  onReconnect,
}: BootScreenProps) {
  return (
    <div className={styles.bootScreen}>
      <div className={styles.bootHostSelector}>{selector}</div>
      <span className={shellStyles.logoMark}>R</span>
      <strong>Riffra</strong>
      {connected && error ? (
        <>
          <small>Could not load the connected Host</small>
          <InlineMessage tone="danger">{error}</InlineMessage>
          <button type="button" disabled={loading} onClick={() => void onRetry()}>
            Retry
          </button>
        </>
      ) : connected ? (
        <small>Loading the connected Host…</small>
      ) : connecting ? (
        <small>Starting the Host…</small>
      ) : (
        <>
          <small>The Host is not connected</small>
          {reason && <InlineMessage tone="danger">{reason}</InlineMessage>}
          <button type="button" onClick={() => void onReconnect()}>
            Reconnect
          </button>
        </>
      )}
    </div>
  );
}
