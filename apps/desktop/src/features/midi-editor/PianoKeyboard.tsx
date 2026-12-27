import { memo, type HTMLAttributes } from 'react';
import type { InstrumentMidiSettings } from '@/model/generated';
import { isBlackKey, midiNoteName } from '@/model/midi';
import { findKeyswitch, isInstrumentPlayable } from '@/features/midi-editor/model/instrument-notes';
import { pitchRowTop } from '@/features/midi-editor/model/pitch-grid';
import styles from './PianoKeyboard.module.css';

interface KeyPreview {
  noteOn: (pitch: number) => void;
  noteOff: (pitch: number) => void;
}

function previewKeyProps(
  { noteOn, noteOff }: KeyPreview,
  pitch: number,
  keyswitchName: string | undefined,
): HTMLAttributes<HTMLDivElement> {
  return {
    role: 'button',
    tabIndex: 0,
    'aria-label': keyswitchName
      ? `Keyswitch ${keyswitchName} · Preview ${midiNoteName(pitch)}`
      : `Preview ${midiNoteName(pitch)}`,
    onPointerDown: (event) => {
      event.preventDefault();
      event.stopPropagation();
      event.currentTarget.setPointerCapture?.(event.pointerId);
      noteOn(pitch);
    },
    onPointerUp: (event) => {
      event.stopPropagation();
      noteOff(pitch);
    },
    onPointerCancel: () => noteOff(pitch),
    onPointerLeave: () => noteOff(pitch),
    onKeyDown: (event) => {
      if (event.key !== 'Enter' && event.key !== ' ') return;
      event.preventDefault();
      event.stopPropagation();
      noteOn(pitch);
    },
    onKeyUp: (event) => {
      if (event.key !== 'Enter' && event.key !== ' ') return;
      event.preventDefault();
      event.stopPropagation();
      noteOff(pitch);
    },
  };
}

interface PianoKeyboardProps {
  pitches: number[];
  rowHeight: number;
  laneHeight: number;
  instrumentSettings: InstrumentMidiSettings | null;
  /** Sounds the pressed keys; `null` leaves the keyboard as the pitch labels alone. */
  preview: KeyPreview | null;
}

export const PianoKeyboard = memo(function PianoKeyboard({
  pitches,
  rowHeight,
  laneHeight,
  instrumentSettings,
  preview,
}: PianoKeyboardProps) {
  const keyswitchFor = (note: number) => findKeyswitch(instrumentSettings, note);
  const instrumentPlayable = (note: number) => isInstrumentPlayable(instrumentSettings, note);
  return (
    <div
      className={styles.pitchKeyboard}
      style={{ height: laneHeight }}
      aria-label="MIDI piano keyboard"
    >
      {pitches.map((pitch) => {
        const keyswitch = keyswitchFor(pitch);
        return (
          <div
            key={pitch}
            className={styles.pianoKey}
            style={{
              top: pitchRowTop(pitch, rowHeight),
              height: rowHeight,
            }}
            data-piano-key={pitch}
            data-pitch={pitch}
            data-octave={pitch % 12 === 0 || undefined}
            data-playable={instrumentSettings ? instrumentPlayable(pitch) : undefined}
            data-keyswitch={keyswitch ? true : undefined}
            {...(preview && previewKeyProps(preview, pitch, keyswitch?.name))}
          >
            <span className={styles.pianoWhiteKey} />
            {isBlackKey(pitch % 12) && (
              <span
                className={styles.pianoBlackKey}
                style={{
                  top: Math.max(1, Math.round(rowHeight * 0.08)),
                  height: Math.max(5, Math.round(rowHeight * 0.75)),
                }}
                aria-hidden="true"
              />
            )}
            <span className={styles.pianoLabel}>
              {midiNoteName(pitch)}
              {keyswitch ? ` · ${keyswitch.name}` : ''}
            </span>
          </div>
        );
      })}
    </div>
  );
});
