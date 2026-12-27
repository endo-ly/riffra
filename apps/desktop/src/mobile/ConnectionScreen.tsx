import { selectHostConnecting, selectHostReady, useMirror, useSessionActions } from '@/session';
import { Spinner } from '@/shared/ui/Spinner';
import styles from './ConnectionScreen.module.css';

/** Shown until the first song arrives: that it is connecting, or why it could not. */
export function ConnectionScreen() {
  const connected = useMirror(selectHostReady);
  const connecting = useMirror(selectHostConnecting);
  const bootstrap = useMirror((mirror) => mirror.bootstrap);
  const hostError = useMirror((mirror) => mirror.hostError);
  const reason = useMirror((mirror) => mirror.hostConnection.reason);
  const { project, host } = useSessionActions();
  const failure =
    (bootstrap.kind === 'error' ? bootstrap.message : null) ??
    hostError ??
    (!connected && !connecting ? (reason ?? 'The computer did not answer.') : null);

  if (failure === null)
    return (
      <div className={styles.screen} role="status">
        <Spinner />
        <p>Connecting…</p>
      </div>
    );
  return (
    <div className={styles.screen} role="alert">
      <h1>Could not connect</h1>
      <p>{failure}</p>
      <button
        type="button"
        onClick={() => void (connected ? project.bootstrap() : host.reconnect())}
      >
        Retry
      </button>
    </div>
  );
}
