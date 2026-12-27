import { useActiveSession, usePlaybackControl, useSessionActions } from '@/session';
import { Icon } from '@/shared/ui/Icon';
import { Spinner } from '@/shared/ui/Spinner';
import { useEditable } from '../hooks/useEditable';
import { SeekBar } from './SeekBar';
import styles from './Transport.module.css';

/** Play, the position in the song, and Loop. */
export function Transport() {
  const playback = usePlaybackControl();
  const editable = useEditable();
  const looping = useActiveSession((active) => active.canonical.work.loopRange.enabled);
  const { toggleLoop } = useSessionActions().transport;

  return (
    <div className={styles.transport} role="group" aria-label="Transport">
      <button
        type="button"
        className={styles.play}
        aria-label={playback.label}
        title={playback.title}
        aria-busy={playback.kind === 'busy' || undefined}
        disabled={playback.disabled || !editable}
        onClick={playback.onPress}
      >
        {playback.kind === 'busy' ? (
          <Spinner />
        ) : (
          <Icon name={playback.kind === 'pause' ? 'pause' : 'play'} />
        )}
      </button>
      <SeekBar disabled={!editable} />
      <button
        type="button"
        className={styles.loop}
        aria-label="Loop"
        aria-pressed={looping}
        disabled={!editable}
        onClick={() => void toggleLoop()}
      >
        <Icon name="loop" />
      </button>
    </div>
  );
}
