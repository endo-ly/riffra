import { memo, useMemo } from 'react';
import type { ClipId, MidiClip } from '@/model/generated';
import styles from './TimelineClip.module.css';

interface MidiClipViewProps {
  clip: MidiClip;
  pixelsPerTick: number;
  lane: number;
  laneHeight: number;
  selected: boolean;
  onSelect: (clipId: ClipId, append?: boolean) => void;
  onMove: (event: React.PointerEvent<HTMLButtonElement>, clip: MidiClip) => void;
  onTrim: (
    event: React.PointerEvent<HTMLSpanElement>,
    clip: MidiClip,
    side: 'left' | 'right',
  ) => void;
  onOpenEditor?: (clip: MidiClip) => void;
  onContextMenu?: (event: React.MouseEvent, clip: MidiClip) => void;
}

const PITCH_RANGE = 128;
const PITCH_FLOOR = 0;
const NOTE_HEIGHT = 2.4;

/** Draws every note of the clip as one horizontal bar of a single path. */
function notesPath(notes: MidiClip['notes'], widthTicks: number): string {
  const visibleNotes = notes.filter(
    (note) => note.note >= PITCH_FLOOR && note.note < PITCH_FLOOR + PITCH_RANGE,
  );
  if (visibleNotes.length === 0) return '';
  const lowPitch = visibleNotes.reduce(
    (min, note) => Math.min(min, note.note),
    PITCH_FLOOR + PITCH_RANGE,
  );
  const highPitch = visibleNotes.reduce((max, note) => Math.max(max, note.note), PITCH_FLOOR);
  const span = Math.max(12, highPitch - lowPitch + 1);
  return visibleNotes
    .map((note) => {
      const x = (note.startTick / widthTicks) * 100;
      const width = Math.max(0.6, (note.durationTicks / widthTicks) * 100);
      const y = 42 - ((note.note - lowPitch + 1) / span) * 30 - (note.velocity / 127) * 4;
      return `M${x.toFixed(2)} ${y.toFixed(2)}h${width.toFixed(2)}v${NOTE_HEIGHT}h${(-width).toFixed(2)}Z`;
    })
    .join('');
}

export const MidiClipView = memo(function MidiClipView(props: MidiClipViewProps) {
  const { clip } = props;
  const widthTicks = Math.max(1, clip.durationTicks);
  const path = useMemo(() => notesPath(clip.notes, widthTicks), [clip.notes, widthTicks]);
  return (
    <button
      data-clip-id={clip.id}
      data-clip-kind="midi"
      aria-pressed={props.selected}
      className={`${styles.clip} ${styles.midiClip} ${props.selected ? styles.selected : ''}`}
      style={{
        left: clip.startTick * props.pixelsPerTick,
        width: Math.max(24, widthTicks * props.pixelsPerTick),
        top: props.lane * props.laneHeight + 6,
        height: props.laneHeight - 12,
        opacity: clip.muted ? 0.48 : 1,
      }}
      onClick={(event) => {
        if (event.ctrlKey || event.shiftKey) {
          props.onSelect(clip.id, true);
        } else if (!props.selected) {
          props.onSelect(clip.id);
        }
      }}
      onPointerDown={(event) => props.onMove(event, clip)}
      onContextMenu={(event) => {
        if ((event.target as HTMLElement).closest('[data-clip-handle]')) return;
        props.onContextMenu?.(event, clip);
      }}
      onDoubleClick={() => props.onOpenEditor?.(clip)}
    >
      <header className={styles.clipHeader}>
        <strong>{clip.name}</strong>
        {clip.muted && <span>MUTED</span>}
      </header>
      <svg className={styles.waveform} viewBox="0 0 100 44" preserveAspectRatio="none" aria-hidden>
        <path d={path} />
      </svg>
      <span
        data-clip-handle
        className={`${styles.trimHandle} ${styles.trimLeft}`}
        onPointerDown={(event) => props.onTrim(event, clip, 'left')}
      />
      <span
        data-clip-handle
        className={`${styles.trimHandle} ${styles.trimRight}`}
        onPointerDown={(event) => props.onTrim(event, clip, 'right')}
      />
    </button>
  );
});
