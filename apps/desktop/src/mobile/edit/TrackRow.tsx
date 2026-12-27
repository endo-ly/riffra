import { memo, useMemo, type CSSProperties } from 'react';
import { AudioWaveform } from '@/features/timeline/content/AudioWaveform';
import { ClipNotes } from '@/features/timeline/content/ClipNotes';
import { buildTrackTimeline } from '@/features/timeline/model/timeline-layout';
import type { AudioAnalysis, ProjectTimebase, Track, TrackId } from '@/model/generated';
import type { TrackClips } from '@/model/session-read-model';
import { resolveTrackColor } from '@/model/track-color';
import { selectTrackWork, selectWork, useMirror } from '@/session';
import { useTrackSwitches } from '../hooks/useTrackSwitches';
import styles from './TrackRow.module.css';

interface TrackRowProps {
  track: Track;
  index: number;
  clips: TrackClips;
  timebase: ProjectTimebase;
  analyses: Readonly<Record<string, AudioAnalysis>>;
  disabled: boolean;
  onOpen: (trackId: TrackId) => void;
}

/** One track: its name and switches in the fixed column, its clips in the lane. */
export const TrackRow = memo(function TrackRow({
  track,
  index,
  clips,
  timebase,
  analyses,
  disabled,
  onOpen,
}: TrackRowProps) {
  const color = useMirror((mirror) => selectTrackWork(mirror, track.id).color);
  const soloActive = useMirror((mirror) =>
    Object.values(selectWork(mirror)?.tracks ?? {}).some((work) => work?.solo),
  );
  const { muted, solo, toggleMuted, toggleSolo } = useTrackSwitches(track.id);
  const timeline = useMemo(() => buildTrackTimeline(clips, timebase), [clips, timebase]);
  const clipStyle = (item: { key: string; startTick: number; endTick: number }) =>
    ({
      '--start': item.startTick,
      '--length': item.endTick - item.startTick,
      '--lane': timeline.lanes.get(item.key) ?? 0,
    }) as CSSProperties;

  return (
    <section
      className={styles.row}
      aria-label={track.name}
      data-inaudible={muted || (soloActive && !solo) || undefined}
      style={
        {
          '--track-color': resolveTrackColor(color, index),
          '--lane-count': timeline.laneCount,
        } as CSSProperties
      }
    >
      <div className={styles.header}>
        <button type="button" className={styles.name} onClick={() => onOpen(track.id)}>
          <span>{track.name}</span>
        </button>
        <button
          type="button"
          className={styles.switch}
          aria-label={`Mute ${track.name}`}
          aria-pressed={muted}
          disabled={disabled}
          onClick={toggleMuted}
        >
          <span data-kind="mute">M</span>
        </button>
        <button
          type="button"
          className={styles.switch}
          aria-label={`Solo ${track.name}`}
          aria-pressed={solo}
          disabled={disabled}
          onClick={toggleSolo}
        >
          <span data-kind="solo">S</span>
        </button>
      </div>
      <div className={styles.lane}>
        {timeline.audioItems.map((item) => {
          const analysis = analyses[item.clip.assetId];
          return (
            <div
              key={item.key}
              className={styles.clip}
              data-muted={item.clip.muted || undefined}
              style={clipStyle(item)}
            >
              {analysis && <AudioWaveform analysis={analysis} clip={item.clip} />}
            </div>
          );
        })}
        {timeline.midiItems.map((item) => (
          <div
            key={item.key}
            className={styles.clip}
            data-muted={item.clip.muted || undefined}
            style={clipStyle(item)}
          >
            <ClipNotes notes={item.clip.notes} durationTicks={item.clip.durationTicks} />
          </div>
        ))}
      </div>
    </section>
  );
});
