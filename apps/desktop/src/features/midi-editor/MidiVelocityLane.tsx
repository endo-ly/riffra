import { useEffect, useRef, useState } from 'react';
import type { Ref } from 'react';
import type { ClipId, MidiNote } from '@/model/generated';
import { midiNoteName } from '@/model/midi';
import { usePointerGesture } from '@/shared/hooks/usePointerGesture';
import { noteSpan } from '@/features/midi-editor/model/note-geometry';
import { isNoteInRange, type VisibleRange } from '@/features/midi-editor/model/visible-range';
import styles from './MidiEditorPanel.module.css';

const VELOCITY_DRAG_THRESHOLD = 3;

interface MidiVelocityLaneProps {
  /** Identity of the Host, session and clip being edited. */
  editScope: string;
  notes: MidiNote[];
  selectedNoteIds: ReadonlySet<string>;
  visibleTicks: number;
  visibleRange: VisibleRange;
  pixelsPerTick: number;
  barLineTicks: number[];
  beatLineTicks: number[];
  height: number;
  playheadRef: Ref<HTMLElement>;
  onSelectNoteIds: (noteIds: string[]) => void;
  onUpdateNotes?: (
    clipId: ClipId,
    updates: { noteId: string; patch: Partial<MidiNote> }[],
  ) => void | PromiseLike<unknown>;
  clipId: ClipId;
  onFocus?: () => void;
  onVelocityChange?: (value: number) => void;
}

export function MidiVelocityLane(props: MidiVelocityLaneProps) {
  const startGesture = usePointerGesture();
  const [drag, setDrag] = useState<{ noteId: string; velocities: Record<string, number> } | null>(
    null,
  );
  const previewGestureRef = useRef(0);
  useEffect(() => {
    startGesture.cancel();
    previewGestureRef.current += 1;
    setDrag(null);
  }, [props.editScope, startGesture]);

  const beginGesture = (event: React.PointerEvent<HTMLButtonElement>, note: MidiNote) => {
    event.preventDefault();
    event.stopPropagation();
    props.onFocus?.();
    const targetIds = props.selectedNoteIds.has(note.id)
      ? props.selectedNoteIds
      : new Set([note.id]);
    if (!props.selectedNoteIds.has(note.id)) props.onSelectNoteIds([note.id]);
    const originY = event.clientY;
    const originValues = new Map(
      props.notes
        .filter((candidate) => targetIds.has(candidate.id))
        .map((candidate) => [candidate.id, candidate.velocity]),
    );
    const bounds = event.currentTarget.parentElement?.getBoundingClientRect();
    if (!bounds || originValues.size === 0) return;
    const gestureId = previewGestureRef.current + 1;
    previewGestureRef.current = gestureId;
    setDrag((current) => ({ noteId: note.id, velocities: current?.velocities ?? {} }));
    const clearPreview = () => {
      if (previewGestureRef.current === gestureId) setDrag(null);
    };
    const valuesAt = (clientY: number) => {
      const delta = Math.round(((originY - clientY) / bounds.height) * 127);
      return Object.fromEntries(
        [...originValues.entries()].map(([id, original]) => [
          id,
          Math.max(1, Math.min(127, original + delta)),
        ]),
      );
    };
    let lastValues: Record<string, number> | null = null;
    const updatePreview = (clientY: number) => {
      const values = valuesAt(clientY);
      if (lastValues && Object.entries(lastValues).every(([id, value]) => values[id] === value))
        return;
      lastValues = values;
      setDrag({ noteId: note.id, velocities: values });
      props.onVelocityChange?.(values[note.id] ?? note.velocity);
    };
    let dragging = false;
    const move = (pointer: PointerEvent) => {
      if (!dragging) {
        if (Math.abs(pointer.clientY - originY) < VELOCITY_DRAG_THRESHOLD) return;
        dragging = true;
      }
      updatePreview(pointer.clientY);
    };
    const finish = (pointer: PointerEvent) => {
      if (!dragging) {
        clearPreview();
        return;
      }
      const values = valuesAt(pointer.clientY);
      updatePreview(pointer.clientY);
      const updates = [...originValues.entries()]
        .filter(([noteId, original]) => original !== values[noteId])
        .map(([noteId]) => ({ noteId, patch: { velocity: values[noteId] } }));
      if (!updates.length) {
        clearPreview();
        return;
      }
      const operation = props.onUpdateNotes?.(props.clipId, updates);
      if (!operation) {
        clearPreview();
        return;
      }
      void Promise.resolve(operation).then(clearPreview, clearPreview);
    };
    startGesture(event, { onMove: move, onEnd: finish, onCancel: clearPreview });
  };

  return (
    <div
      className={styles.velocityLane}
      data-velocity-lane
      style={{ width: props.visibleTicks * props.pixelsPerTick, height: props.height }}
      onPointerDown={(event) => {
        if (!(event.target as HTMLElement).closest('[data-velocity-note-id]')) {
          props.onSelectNoteIds([]);
        }
      }}
    >
      {props.barLineTicks.map((tick) => (
        <i
          key={`bar-${tick}`}
          className={styles.velocityBarLine}
          style={{ left: tick * props.pixelsPerTick }}
        />
      ))}
      {props.beatLineTicks.map((tick) => (
        <i
          key={`beat-${tick}`}
          className={styles.velocityBeatLine}
          style={{ left: tick * props.pixelsPerTick }}
        />
      ))}
      <i ref={props.playheadRef} className={styles.editorPlayhead} style={{ display: 'none' }} />
      {props.notes
        .filter(
          (note) =>
            // The grabbed bar holds the pointer capture, so it stays while the view scrolls.
            note.id === drag?.noteId ||
            isNoteInRange(note, props.visibleRange, props.pixelsPerTick),
        )
        .map((note) => {
          const velocity = drag?.velocities[note.id] ?? note.velocity;
          return (
            <button
              key={note.id}
              type="button"
              data-velocity-note-id={note.id}
              className={`${styles.velocityBar} ${props.selectedNoteIds.has(note.id) ? styles.velocitySelected : ''}`}
              aria-label={`${midiNoteName(note.note)} velocity ${velocity}`}
              style={{
                ...noteSpan(note.startTick, note.durationTicks, props.pixelsPerTick),
                height: `${Math.max(2, (velocity / 127) * (props.height - 8))}px`,
              }}
              onPointerDown={(event) => beginGesture(event, note)}
            />
          );
        })}
    </div>
  );
}
