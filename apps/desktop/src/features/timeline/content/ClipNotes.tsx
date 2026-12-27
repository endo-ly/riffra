import { useMemo } from 'react';
import type { MidiClip } from '@/model/generated';
import styles from './ClipContent.module.css';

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

export function ClipNotes({
  notes,
  durationTicks,
}: {
  notes: MidiClip['notes'];
  durationTicks: number;
}) {
  const widthTicks = Math.max(1, durationTicks);
  const path = useMemo(() => notesPath(notes, widthTicks), [notes, widthTicks]);
  return (
    <svg
      className={`${styles.waveform} ${styles.notes}`}
      viewBox="0 0 100 44"
      preserveAspectRatio="none"
      aria-hidden
    >
      <path d={path} />
    </svg>
  );
}
