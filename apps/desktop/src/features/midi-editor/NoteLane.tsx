import type { CSSProperties, Dispatch, SetStateAction, RefObject } from 'react';
import { memo } from 'react';
import type { MidiClip, MidiNote } from '@/model/generated';
import { isBlackKey, midiNoteName } from '@/model/midi';
import type { usePointerGesture } from '@/shared/hooks/usePointerGesture';
import { useStableCallback } from '@/shared/hooks/useStableCallback';
import {
  isPitchInLane,
  noteBox,
  noteIdsInBounds,
} from '@/features/midi-editor/model/note-geometry';
import { pitchFromClientY, pitchRowTop, PITCH_LOW } from '@/features/midi-editor/model/pitch-grid';
import { isNoteInRange, type VisibleRange } from '@/features/midi-editor/model/visible-range';
import type { MidiGhostNote } from '@/features/midi-editor/model/ghost-notes';
import type { MidiClipBeforeNote } from '@/session';
import type { useNoteDrag } from '@/features/midi-editor/hooks/useNoteDrag';
import styles from './NoteLane.module.css';
import sharedStyles from './MidiEditorPanel.module.css';

interface Rect {
  left: number;
  top: number;
  width: number;
  height: number;
}
interface NoteLaneProps {
  clip: MidiClip;
  laneHeight: number;
  laneWidth: number;
  pixelsPerTick: number;
  rowHeight: number;
  visibleRange: VisibleRange;
  onHoverPitch: (pitch: number | null) => void;
  tool: 'pointer' | 'draw';
  setNoteContextMenu: Dispatch<SetStateAction<{ x: number; y: number; noteId: string } | null>>;
  editorRef: RefObject<HTMLDivElement | null>;
  setDrawPreview: Dispatch<SetStateAction<Rect | null>>;
  setMarquee: Dispatch<SetStateAction<Rect | null>>;
  setSelectedNoteIds: Dispatch<SetStateAction<string[]>>;
  selectedNoteIds: ReadonlySet<string>;
  placeTick: (tick: number, free: boolean) => number;
  newNoteLength: number;
  addNoteAt: (lane: HTMLElement, x: number, y: number, duration: number, free: boolean) => unknown;
  startGesture: ReturnType<typeof usePointerGesture>;
  marquee: Rect | null;
  drawPreview: Rect | null;
  lanePlayheadRef: RefObject<HTMLElement | null>;
  barLineTicks: number[];
  beatLineTicks: number[];
  subdivisionLineTicks: number[];
  ghostNotes: MidiGhostNote[];
  pitchRows: number[];
  notes: MidiNote[];
  dragging: ReturnType<typeof useNoteDrag>['dragging'];
  warnedNoteIds: Set<string>;
  highlightedNoteIds: ReadonlySet<string>;
  changeBeforeNotes: MidiClipBeforeNote[];
  handlePointerDown: ReturnType<typeof useNoteDrag>['handlePointerDown'];
  suppressNoteClickRef: ReturnType<typeof useNoteDrag>['suppressNoteClickRef'];
  dragReadout: { text: string; style: CSSProperties } | null;
}
const NOTE_LABEL_MIN_WIDTH = 30;
const NOTE_LABEL_MIN_HEIGHT = 11;
export const NoteLane = memo(function NoteLane({
  clip,
  laneHeight,
  laneWidth,
  pixelsPerTick,
  rowHeight,
  visibleRange,
  onHoverPitch,
  tool,
  setNoteContextMenu,
  editorRef,
  setDrawPreview,
  setMarquee,
  setSelectedNoteIds,
  selectedNoteIds,
  placeTick,
  newNoteLength,
  addNoteAt,
  startGesture,
  marquee,
  drawPreview,
  lanePlayheadRef,
  barLineTicks,
  beatLineTicks,
  subdivisionLineTicks,
  ghostNotes,
  pitchRows,
  notes,
  dragging,
  warnedNoteIds,
  highlightedNoteIds,
  changeBeforeNotes,
  handlePointerDown,
  suppressNoteClickRef,
  dragReadout,
}: NoteLaneProps) {
  const movedNotes = dragging?.copying ? undefined : dragging?.previewNotes;
  // A drag may outlive the render it started in, so it selects among the notes shown when it ends.
  const noteIdsInClientRect = useStableCallback(
    (lane: HTMLElement, rect: { left: number; top: number; right: number; bottom: number }) => {
      const origin = lane.getBoundingClientRect();
      return noteIdsInBounds(
        notes.map((note) => movedNotes?.[note.id] ?? note),
        {
          left: rect.left - origin.left,
          top: rect.top - origin.top,
          right: rect.right - origin.left,
          bottom: rect.bottom - origin.top,
        },
        pixelsPerTick,
        rowHeight,
      );
    },
  );
  const noteStyle = (note: MidiNote): CSSProperties => ({
    ...noteBox(note.note, note.startTick, note.durationTicks, pixelsPerTick, rowHeight),
    opacity: Math.max(0.45, 0.4 + (note.velocity / 127) * 0.6),
  });
  return (
    <div
      className={styles.lane}
      data-midi-lane
      style={{ height: laneHeight, width: laneWidth }}
      onPointerMove={(event) => {
        const bounds = event.currentTarget.getBoundingClientRect();
        onHoverPitch(pitchFromClientY(event.clientY, bounds.top, rowHeight));
      }}
      onPointerLeave={() => onHoverPitch(null)}
      onPointerDown={(event) => {
        setNoteContextMenu(null);
        editorRef.current?.focus();
        const target = event.target as HTMLElement;
        if (target.closest('[data-note-id]')) return;
        const lane = event.currentTarget;
        const bounds = lane.getBoundingClientRect();
        const originX = event.clientX;
        const originY = event.clientY;
        const append = event.ctrlKey || event.shiftKey;
        const draw = tool === 'draw';
        const move = (pointer: PointerEvent) =>
          draw
            ? setDrawPreview({
                left: Math.min(originX, pointer.clientX) - bounds.left,
                top: pitchRowTop(
                  pitchFromClientY(originY, bounds.top, rowHeight, true) ?? PITCH_LOW,
                  rowHeight,
                ),
                width: Math.abs(pointer.clientX - originX),
                height: rowHeight - 1,
              })
            : setMarquee({
                left: Math.min(originX, pointer.clientX) - bounds.left,
                top: Math.min(originY, pointer.clientY) - bounds.top,
                width: Math.abs(pointer.clientX - originX),
                height: Math.abs(pointer.clientY - originY),
              });
        const finish = (pointer: PointerEvent) => {
          const width = Math.abs(pointer.clientX - originX);
          const height = Math.abs(pointer.clientY - originY);
          if (draw) {
            const left = Math.min(originX, pointer.clientX);
            const right = Math.max(originX, pointer.clientX);
            const rawStart = (left - bounds.left) / pixelsPerTick;
            const rawEnd = (right - bounds.left) / pixelsPerTick;
            const startTick = placeTick(rawStart, pointer.altKey);
            const endTick = Math.max(startTick, placeTick(rawEnd, pointer.altKey));
            const durationTicks = endTick - startTick || newNoteLength;
            void Promise.resolve(addNoteAt(lane, left, originY, durationTicks, pointer.altKey));
          } else if (width < 4 && height < 4) {
            setSelectedNoteIds([]);
          } else {
            const ids = noteIdsInClientRect(lane, {
              left: Math.min(originX, pointer.clientX),
              right: Math.max(originX, pointer.clientX),
              top: Math.min(originY, pointer.clientY),
              bottom: Math.max(originY, pointer.clientY),
            });
            setSelectedNoteIds((current) => (append ? [...new Set([...current, ...ids])] : ids));
          }
          setMarquee(null);
          setDrawPreview(null);
        };
        const cancel = () => {
          setMarquee(null);
          setDrawPreview(null);
        };
        startGesture(event, { onMove: move, onEnd: finish, onCancel: cancel });
      }}
      onDoubleClick={(event) => {
        if (tool === 'draw') return;
        if ((event.target as HTMLElement).closest('[data-note-id]')) return;
        event.preventDefault();
        void Promise.resolve(
          addNoteAt(event.currentTarget, event.clientX, event.clientY, newNoteLength, event.altKey),
        );
      }}
    >
      <div
        className={styles.clipEnd}
        style={{ left: clip.durationTicks * pixelsPerTick }}
        aria-hidden="true"
      />
      {marquee && <div className={styles.marquee} style={marquee} />}
      {drawPreview && <div className={styles.drawPreview} style={drawPreview} />}
      <i
        ref={lanePlayheadRef}
        className={sharedStyles.editorPlayhead}
        style={{ display: 'none' }}
      />
      {barLineTicks.map((tick) => (
        <i key={tick} className={styles.barLine} style={{ left: tick * pixelsPerTick }} />
      ))}
      {beatLineTicks.map((tick) => (
        <i key={tick} className={styles.beatLine} style={{ left: tick * pixelsPerTick }} />
      ))}
      {subdivisionLineTicks.map((tick) => (
        <i
          key={`subdivision-${tick}`}
          className={styles.subdivisionLine}
          data-grid-subdivision
          style={{ left: tick * pixelsPerTick }}
        />
      ))}
      {ghostNotes
        .filter(
          (ghost) =>
            isPitchInLane(ghost.pitch) && isNoteInRange(ghost, visibleRange, pixelsPerTick),
        )
        .map((ghost) => (
          <div
            key={ghost.id}
            data-ghost-note-id={ghost.id}
            aria-hidden="true"
            className={styles.ghostNote}
            style={
              {
                ...noteBox(
                  ghost.pitch,
                  ghost.startTick,
                  ghost.durationTicks,
                  pixelsPerTick,
                  rowHeight,
                ),
                '--ghost-color': ghost.trackColor,
              } as CSSProperties
            }
          />
        ))}
      {changeBeforeNotes
        .filter(
          (before) =>
            isPitchInLane(before.pitch) && isNoteInRange(before, visibleRange, pixelsPerTick),
        )
        .map((before) => (
          <div
            key={before.key}
            data-change-before-note
            aria-hidden="true"
            className={styles.changeBeforeNote}
            style={noteBox(
              before.pitch,
              before.startTick,
              before.durationTicks,
              pixelsPerTick,
              rowHeight,
            )}
          />
        ))}
      {pitchRows.map((pitch) => (
        <div
          key={pitch}
          className={`${styles.pitchRow} ${isBlackKey(pitch % 12) ? styles.pitchBlack : ''} ${pitch % 12 === 0 ? styles.pitchOctave : ''}`}
          data-pitch={pitch}
          style={{ top: pitchRowTop(pitch, rowHeight), height: rowHeight }}
        />
      ))}
      {notes
        .filter(
          (note) =>
            isPitchInLane(note.note) &&
            // The grabbed note holds the pointer capture, so it stays wherever it goes.
            (note.id === dragging?.noteId ||
              isNoteInRange(movedNotes?.[note.id] ?? note, visibleRange, pixelsPerTick)),
        )
        .map((note) => {
          const preview = movedNotes?.[note.id];
          const visibleNote = preview ?? note;
          return (
            <span
              key={note.id}
              title={
                visibleNote.lyric == null
                  ? midiNoteName(visibleNote.note)
                  : `${visibleNote.lyric} (${midiNoteName(visibleNote.note)})`
              }
              data-note-id={note.id}
              data-midi-warning={warnedNoteIds.has(note.id) || undefined}
              data-change-highlighted={highlightedNoteIds.has(note.id) || undefined}
              className={`${styles.note} ${preview ? styles.dragging : ''} ${selectedNoteIds.has(note.id) ? styles.selected : ''}`}
              style={noteStyle(visibleNote)}
              onPointerDown={(event) => handlePointerDown(event, note, 'move')}
              onClick={(event) => {
                event.stopPropagation();
                editorRef.current?.focus();
                if (suppressNoteClickRef.current) {
                  suppressNoteClickRef.current = false;
                  return;
                }
                setSelectedNoteIds((current) =>
                  event.ctrlKey || event.shiftKey
                    ? current.includes(note.id)
                      ? current.filter((id) => id !== note.id)
                      : [...current, note.id]
                    : [note.id],
                );
              }}
              onContextMenu={(event) => {
                event.preventDefault();
                event.stopPropagation();
                editorRef.current?.focus();
                if (!selectedNoteIds.has(note.id)) setSelectedNoteIds([note.id]);
                setNoteContextMenu({ x: event.clientX, y: event.clientY, noteId: note.id });
              }}
            >
              {visibleNote.durationTicks * pixelsPerTick >= NOTE_LABEL_MIN_WIDTH &&
                rowHeight >= NOTE_LABEL_MIN_HEIGHT && (
                  <span className={styles.noteLabel}>
                    {visibleNote.lyric ?? midiNoteName(visibleNote.note)}
                  </span>
                )}
              <i
                className={styles.resizeStart}
                onPointerDown={(event) => handlePointerDown(event, note, 'resizeStart')}
              />
              <i
                className={styles.resizeEnd}
                onPointerDown={(event) => handlePointerDown(event, note, 'resizeEnd')}
              />
            </span>
          );
        })}
      {dragging?.copying &&
        Object.values(dragging.previewNotes)
          .filter((copy) => isNoteInRange(copy, visibleRange, pixelsPerTick))
          .map((copy) => (
            <span
              key={`copy-${copy.id}`}
              aria-hidden="true"
              className={`${styles.note} ${styles.dragging}`}
              style={noteStyle(copy)}
            />
          ))}
      {dragReadout && (
        <span className={styles.dragReadout} style={dragReadout.style}>
          {dragReadout.text}
        </span>
      )}
    </div>
  );
});
