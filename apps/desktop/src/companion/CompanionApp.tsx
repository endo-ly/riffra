import { useState } from 'react';
import { selectCanonical, useMirror, useSessionRuntime } from '@/session';
import { ToastStack } from '@/shared/ui/message/ToastStack';
import { ListenScreen } from './ListenScreen';
import { MixScreen } from './MixScreen';
import { PlaybackBar } from './PlaybackBar';
import { TopBar } from './TopBar';
import { VersionsScreen } from './VersionsScreen';
import { useCompanionAudition } from './useCompanionAudition';
import styles from './CompanionApp.module.css';

type CompanionTab = 'listen' | 'mix' | 'versions';

export function CompanionApp() {
  useSessionRuntime();
  const canonical = useMirror(selectCanonical);
  const [tab, setTab] = useState<CompanionTab>('listen');
  const audition = useCompanionAudition();
  const connected = audition.connected;
  const activeRevision = audition.activeSlot === 'a' ? audition.versionA : audition.versionB;
  const compare = (a: number, b: number) => {
    audition.compare(a, b);
    setTab('listen');
  };
  return (
    <div className={styles.app}>
      <TopBar />
      <main className={styles.content}>
        {!canonical ? (
          <p className={styles.loading}>Loading…</p>
        ) : tab === 'listen' ? (
          <ListenScreen audition={audition} />
        ) : tab === 'mix' ? (
          <MixScreen disabled={!connected} />
        ) : (
          <VersionsScreen disabled={!connected} onCompare={compare} />
        )}
      </main>
      <div className={styles.toasts}>
        <ToastStack />
      </div>
      {(audition.updateAvailable || audition.rendering) && (
        <div className={styles.actions}>
          {audition.rendering ? (
            <div className={styles.rendering} role="status">
              <span>Rendering…</span>
              <button
                type="button"
                className={styles.cancel}
                onClick={() => audition.cancelRender()}
              >
                Cancel
              </button>
            </div>
          ) : (
            <button
              type="button"
              className={styles.update}
              disabled={!connected}
              onClick={() => audition.updateAudition()}
            >
              Update
            </button>
          )}
        </div>
      )}
      <PlaybackBar
        snapshot={audition.snapshot}
        rendering={audition.rendering}
        canRender={connected && activeRevision !== null}
        onToggle={audition.togglePlayback}
        onSeek={audition.seek}
      />
      <nav className={styles.nav} aria-label="Sections">
        {(
          [
            ['listen', 'Listen'],
            ['mix', 'Mix'],
            ['versions', 'Versions'],
          ] as const
        ).map(([value, label]) => (
          <button
            key={value}
            type="button"
            className={styles.navButton}
            aria-pressed={tab === value}
            onClick={() => setTab(value)}
          >
            {label}
          </button>
        ))}
      </nav>
    </div>
  );
}
