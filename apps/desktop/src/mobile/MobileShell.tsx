import {
  selectCanonical,
  selectHostConnecting,
  selectHostReady,
  selectProjectState,
  useMirror,
  usePlaybackControl,
  useSessionActions,
} from '@/session';
import { Icon } from '@/shared/ui/Icon';
import { Spinner } from '@/shared/ui/Spinner';
import styles from './MobileShell.module.css';

export default function MobileShell({ onOpenDesktopView }: { onOpenDesktopView?: () => void }) {
  const connected = useMirror(selectHostReady);
  const connecting = useMirror(selectHostConnecting);
  const bootstrap = useMirror((mirror) => mirror.bootstrap);
  const hostError = useMirror((mirror) => mirror.hostError);
  const reason = useMirror((mirror) => mirror.hostConnection.reason);
  const canonical = useMirror(selectCanonical);
  const projectState = useMirror(selectProjectState);
  const { project, host } = useSessionActions();
  const playback = usePlaybackControl();
  const projectId = projectState?.activeProjectId ?? null;
  const title =
    canonical?.session.projectName?.trim() ||
    projectState?.projects.find((project) => project.projectId === projectId)?.name ||
    'Untitled Project';

  const bootstrapError = bootstrap.kind === 'error' ? bootstrap.message : null;
  const failing =
    bootstrapError ?? hostError ?? (!connected && !connecting ? reason : null) ?? null;
  const waiting =
    !failing && (connecting || bootstrap.kind === 'idle' || bootstrap.kind === 'loading');
  const ready = connected && bootstrap.kind === 'ready';

  const retry = () => {
    if (connected) void project.bootstrap();
    else void host.reconnect();
  };

  return (
    <main className={styles.shell}>
      <header className={styles.header}>
        <h1 className={styles.title}>{title}</h1>
        {onOpenDesktopView && (
          <button type="button" className={styles.switchView} onClick={onOpenDesktopView}>
            Desktop view
          </button>
        )}
      </header>
      {failing ? (
        <div className={styles.connection} role="alert">
          <p>{failing}</p>
          <button type="button" className={styles.retry} onClick={retry}>
            Retry
          </button>
        </div>
      ) : waiting ? (
        <p className={styles.connection} role="status">
          Connecting…
        </p>
      ) : null}
      <div className={styles.playback}>
        <button
          type="button"
          className={styles.play}
          aria-label={playback.label}
          title={playback.title}
          aria-busy={playback.kind === 'busy' || undefined}
          disabled={playback.disabled || !ready}
          onClick={playback.onPress}
        >
          {playback.kind === 'busy' ? (
            <Spinner />
          ) : (
            <Icon name={playback.kind === 'pause' ? 'pause' : 'play'} />
          )}
        </button>
      </div>
    </main>
  );
}
