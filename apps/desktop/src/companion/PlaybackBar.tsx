import type { AuditionPlayerSnapshot } from './audition-player';
import { formatPlaybackTime } from './model/format';
import { Icon } from '@/shared/ui/Icon';
import styles from './PlaybackBar.module.css';

interface PlaybackBarProps {
  snapshot: AuditionPlayerSnapshot;
  rendering: boolean;
  canRender: boolean;
  onToggle: () => void;
  onSeek: (seconds: number) => void;
}

export function PlaybackBar({
  snapshot,
  rendering,
  canRender,
  onToggle,
  onSeek,
}: PlaybackBarProps) {
  const hasSource = snapshot.url !== null;
  const canSeek = hasSource && snapshot.duration > 0;
  return (
    <div className={styles.bar} role="group" aria-label="Playback">
      <button
        type="button"
        className={styles.play}
        aria-label={snapshot.playing ? 'Pause' : 'Play'}
        disabled={!snapshot.playing && (rendering || (!hasSource && !canRender))}
        onClick={onToggle}
      >
        <Icon name={snapshot.playing ? 'pause' : 'play'} />
      </button>
      <span className={styles.time}>{formatPlaybackTime(snapshot.position)}</span>
      <input
        type="range"
        className={styles.seek}
        aria-label="Seek"
        min={0}
        max={canSeek ? snapshot.duration : 0}
        step={0.1}
        value={Math.min(snapshot.position, canSeek ? snapshot.duration : 0)}
        disabled={!canSeek}
        onChange={(event) => onSeek(Number(event.currentTarget.value))}
      />
      <span className={styles.time}>{formatPlaybackTime(snapshot.duration)}</span>
    </div>
  );
}
