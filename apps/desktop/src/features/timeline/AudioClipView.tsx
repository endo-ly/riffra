import { memo } from 'react';
import type { ClipId, AudioAnalysis, AudioClip, ProjectTimebase } from '@/model/generated';
import { AudioWaveform } from './content/AudioWaveform';
import { clipDurationTicks } from '@/model/clip-time';
import styles from './TimelineClip.module.css';

interface AudioClipViewProps {
  clip: AudioClip;
  analysis?: AudioAnalysis | null;
  timebase: ProjectTimebase;
  pixelsPerTick: number;
  lane: number;
  laneHeight: number;
  selected: boolean;
  missing: boolean;
  onSelect: (clipId: ClipId, append?: boolean) => void;
  onMove: (event: React.PointerEvent<HTMLButtonElement>, clip: AudioClip) => void;
  onTrim: (
    event: React.PointerEvent<HTMLSpanElement>,
    clip: AudioClip,
    side: 'left' | 'right',
    sourceFrames: number,
  ) => void;
  onFade: (event: React.PointerEvent<HTMLSpanElement>, clip: AudioClip, side: 'in' | 'out') => void;
  onContextMenu?: (event: React.MouseEvent, clip: AudioClip) => void;
}

export const AudioClipView = memo(function AudioClipView(props: AudioClipViewProps) {
  const { clip } = props;
  const duration = clipDurationTicks(clip, props.timebase);
  const rangeFrames = Math.max(1, clip.sourceRange.end - clip.sourceRange.start);
  const sourceFrames = props.analysis?.samples ?? clip.sourceRange.end;
  const loopBoundaries = clip.loopEnabled
    ? Math.max(0, Math.ceil(clip.timelineDuration.frames / rangeFrames) - 1)
    : 0;
  return (
    <button
      data-clip-id={clip.id}
      aria-pressed={props.selected}
      className={`${styles.clip} ${props.selected ? styles.selected : ''} ${clip.loopEnabled ? styles.looped : ''} ${props.missing ? styles.missingClip : ''}`}
      style={{
        left: clip.startTick * props.pixelsPerTick,
        width: Math.max(24, duration * props.pixelsPerTick),
        top: props.lane * props.laneHeight + 6,
        height: props.laneHeight - 12,
        opacity: clip.muted ? 0.48 : 1,
      }}
      onPointerDown={(event) => props.onMove(event, clip)}
      onClick={(event) => {
        if (!event.ctrlKey && !props.selected) props.onSelect(clip.id);
      }}
      onContextMenu={(event) => {
        if ((event.target as HTMLElement).closest('[data-clip-handle]')) return;
        props.onContextMenu?.(event, clip);
      }}
      title={`Click to select · Drag to move · ${clip.name} · ${(clip.timelineDuration.frames / clip.sourceSampleRate).toFixed(2)} s`}
    >
      {!props.missing && <AudioWaveform analysis={props.analysis} clip={clip} />}
      <header className={styles.clipHeader}>
        <strong>{clip.name}</strong>
        <span>
          {props.missing
            ? 'MISSING SOURCE'
            : clip.muted
              ? 'MUTED'
              : clip.loopEnabled
                ? 'LOOP'
                : `${clip.gainDb > 0 ? '+' : ''}${clip.gainDb.toFixed(1)} dB`}
        </span>
      </header>
      {props.missing && <div className={styles.missingClipLabel}>MISSING SOURCE</div>}
      {!props.missing && (
        <div className={styles.clipGainLine} style={{ top: `${50 - clip.gainDb * 0.7}%` }} />
      )}
      {Array.from({ length: loopBoundaries }, (_, index) => (
        <i
          className={styles.loopBoundary}
          key={index}
          style={{
            left: `${(((index + 1) * rangeFrames) / clip.timelineDuration.frames) * 100}%`,
          }}
        />
      ))}
      <span
        data-clip-handle
        className={`${styles.trimHandle} ${styles.trimLeft}`}
        onPointerDown={(event) => props.onTrim(event, clip, 'left', sourceFrames)}
      />
      <span
        data-clip-handle
        className={`${styles.trimHandle} ${styles.trimRight}`}
        onPointerDown={(event) => props.onTrim(event, clip, 'right', sourceFrames)}
      />
      <span
        data-clip-handle
        className={`${styles.fadeHandle} ${styles.fadeIn}`}
        style={{ left: `${(clip.fadeIn.frames / clip.timelineDuration.frames) * 100}%` }}
        onPointerDown={(event) => props.onFade(event, clip, 'in')}
      />
      <span
        data-clip-handle
        className={`${styles.fadeHandle} ${styles.fadeOut}`}
        style={{ left: `${100 - (clip.fadeOut.frames / clip.timelineDuration.frames) * 100}%` }}
        onPointerDown={(event) => props.onFade(event, clip, 'out')}
      />
    </button>
  );
});
