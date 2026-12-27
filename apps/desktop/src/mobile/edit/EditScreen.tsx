import { useCallback, type CSSProperties } from 'react';
import { useWaveformAnalyses } from '@/features/timeline/hooks/useWaveformAnalyses';
import { sessionEndTick } from '@/model/clip-time';
import type { TrackId } from '@/model/generated';
import type { TrackClips } from '@/model/session-read-model';
import { useActiveSession, useSessionActions } from '@/session';
import { useEditable } from '../hooks/useEditable';
import { SONG_END_PADDING, TRACK_COLUMN_WIDTH } from '../model/timeline-view';
import { EditRuler } from './EditRuler';
import styles from './EditScreen.module.css';
import { TrackRow } from './TrackRow';
import { useEditViewport } from './useEditViewport';

const NO_CLIPS: TrackClips = { audio: [], midi: [] };

interface EditScreenProps {
  onOpenTrack: (trackId: TrackId) => void;
}

export function EditScreen({ onOpenTrack }: EditScreenProps) {
  const empty = useActiveSession((active) => active.session.arrangement.tracks.length === 0);
  return empty ? (
    <p className={styles.empty}>No tracks yet</p>
  ) : (
    <TrackLanes onOpenTrack={onOpenTrack} />
  );
}

/** Every track of the song with its clips along time. */
function TrackLanes({ onOpenTrack }: EditScreenProps) {
  const session = useActiveSession((active) => active.session);
  const clipsByTrack = useActiveSession((active) => active.readModel.clipsByTrack);
  const loopRange = useActiveSession((active) => active.canonical.work.loopRange);
  const { tracks, timebase, audioClips } = session.arrangement;
  const songTicks = sessionEndTick(session);
  const analyses = useWaveformAnalyses(audioClips);
  const editable = useEditable();
  const { seek } = useSessionActions().transport;
  const { scrollerRef, contentRef, playheadRef, labelEveryBars } = useEditViewport(
    timebase,
    songTicks,
  );
  const seekTo = useCallback((tick: number) => void seek(tick), [seek]);

  return (
    <div ref={scrollerRef} className={styles.scroller}>
      <div
        ref={contentRef}
        className={styles.content}
        style={
          {
            '--track-column': `${TRACK_COLUMN_WIDTH}px`,
            '--song-ticks': songTicks,
            '--song-end-padding': `${SONG_END_PADDING}px`,
          } as CSSProperties
        }
      >
        <EditRuler
          timebase={timebase}
          songTicks={songTicks}
          labelEveryBars={labelEveryBars}
          loopRange={loopRange}
          disabled={!editable}
          onSeek={seekTo}
        />
        {tracks.map((track, index) => (
          <TrackRow
            key={track.id}
            track={track}
            index={index}
            clips={clipsByTrack.get(track.id) ?? NO_CLIPS}
            timebase={timebase}
            analyses={analyses}
            disabled={!editable}
            onOpen={onOpenTrack}
          />
        ))}
        <div className={styles.playheadLane} aria-hidden="true">
          <div ref={playheadRef} className={styles.playhead} />
        </div>
      </div>
    </div>
  );
}
