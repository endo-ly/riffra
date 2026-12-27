import { memo, useCallback, useEffect, useMemo, useRef, useState, type CSSProperties } from 'react';
import type { TrackId } from '@/model/generated';
import type { MidiGhostNote } from '@/features/midi-editor/model/ghost-notes';
import {
  clipGridTicks,
  showsBeatGrid,
  snapClipTick,
  snapGridTicks,
  type SnapGrid,
} from '@/model/clip-grid';
import { formatMusicalLength, formatMusicalPosition } from '@/model/time-format';
import { musicalGridTicks, snapToBar, ticksPerBar, ticksPerBeat } from '@/model/timebase';
import { midiNoteName } from '@/model/midi';
import {
  isTrackInstrumentPlayable,
  matchMidiClipChangeHighlight,
  selectMidiClip,
  selectRuntimeReady,
  selectStoppedPlayheadTick,
  selectTrack,
  selectTrackColor,
  useActiveSession,
  useAtComputer,
  useChangeHighlight,
  useInstrumentMidiInspection,
  useMirror,
  useMissingDeviceIds,
  useSessionActions,
  useSessionApi,
  useView,
} from '@/session';
import { logNativeError } from '@/native/invoke';
import { usePointerGesture } from '@/shared/hooks/usePointerGesture';
import { ContextMenu } from '@/shared/ui/ContextMenu';
import { collectGhostNotes } from '@/features/midi-editor/model/ghost-notes';
import { PITCH_HIGH, PITCH_LOW, pitchRowTop } from '@/features/midi-editor/model/pitch-grid';
import { MidiEditorRuler } from './MidiEditorRuler';
import { MidiEditorToolbar } from './MidiEditorToolbar';
import { MidiVelocityLane } from './MidiVelocityLane';
import { NoteLane } from './NoteLane';
import { PianoKeyboard } from './PianoKeyboard';
import { LANE_LABEL_WIDTH } from '@/features/midi-editor/model/pitch-grid';
import { useMidiEditorViewport } from '@/features/midi-editor/hooks/useMidiEditorViewport';
import { useMidiPreview } from '@/features/midi-editor/hooks/useMidiPreview';
import { useNoteDrag } from '@/features/midi-editor/hooks/useNoteDrag';
import { useNoteEditing } from '@/features/midi-editor/hooks/useNoteEditing';
import { usePitchHover } from '@/features/midi-editor/hooks/usePitchHover';
import styles from './MidiEditorPanel.module.css';

type MidiEditorTool = 'pointer' | 'draw';

const EMPTY_GHOSTS: MidiGhostNote[] = [];

export const MidiEditorPanel = memo(function MidiEditorPanel() {
  const api = useSessionApi();
  const canPreview = useAtComputer();
  const activeMidiClipId = useView((view) => view.workspace.lower.activeMidiClipId);
  const clip = useMirror((mirror) => selectMidiClip(mirror, activeMidiClipId));
  const { canonical, session } = useActiveSession();
  const { arrangement } = session;
  const { work } = canonical;
  const { sessionId } = session;
  const trackColor = useMirror((mirror) => {
    const owner = selectTrack(mirror, clip?.trackId ?? null);
    return owner ? selectTrackColor(mirror, owner.id) : null;
  });
  const hostGeneration = useMirror((mirror) => mirror.hostScope.hostGeneration);
  const { playhead, seek } = useSessionActions().transport;
  const stoppedTick = useMirror(selectStoppedPlayheadTick);
  const playing = useMirror((mirror) => mirror.transportStatus?.state === 'playing');
  const runtimeReady = useMirror(selectRuntimeReady);
  const missingDeviceIds = useMissingDeviceIds();
  const playable = useMirror((mirror) =>
    isTrackInstrumentPlayable(selectTrack(mirror, clip?.trackId ?? null), missingDeviceIds),
  );
  const { inspection } = useInstrumentMidiInspection(clip?.trackId ?? null);
  const [ghostsVisible, setGhostsVisible] = useState(true);
  const ghostNotes = useMemo(
    () =>
      ghostsVisible
        ? collectGhostNotes(clip, arrangement.midiClips, arrangement.tracks, work)
        : EMPTY_GHOSTS,
    [clip, arrangement.midiClips, arrangement.tracks, work, ghostsVisible],
  );
  const instrumentSettings = useMirror(
    (mirror) => selectTrack(mirror, clip?.trackId ?? null)?.instrument?.midi ?? null,
  );
  const warnedNoteIds = useMemo(
    () => new Set(inspection?.warnings.map((warning) => warning.noteId) ?? []),
    [inspection],
  );
  const changeHighlight = useChangeHighlight();
  const { highlightedNoteIds, beforeNotes: changeBeforeNotes } = useMemo(
    () => matchMidiClipChangeHighlight(changeHighlight, clip),
    [changeHighlight, clip],
  );
  const startGesture = usePointerGesture();
  const editorRef = useRef<HTMLDivElement>(null);
  const [snap, setSnap] = useState<SnapGrid>('1/16');
  const [lastUsedVelocity, setLastUsedVelocity] = useState(96);
  const { rollRef, setHoverPitch } = usePitchHover();
  const [tool, setTool] = useState<MidiEditorTool>('pointer');
  const [previewEnabled, setPreviewEnabled] = useState(true);
  const [marquee, setMarquee] = useState<{
    left: number;
    top: number;
    width: number;
    height: number;
  } | null>(null);
  const [drawPreview, setDrawPreview] = useState<{
    left: number;
    top: number;
    width: number;
    height: number;
  } | null>(null);
  const clipId = clip?.id;
  const hasClip = clip !== null;
  const beatTicks = ticksPerBeat(arrangement.timebase);
  const barTicks = ticksPerBar(arrangement.timebase);
  const {
    pixelsPerTick,
    rowHeight,
    visibleTicks,
    visibleRange,
    stepHorizontalZoom,
    stepVerticalZoom,
    laneViewportRef,
    rulerContentRef,
    velocityContentRef,
    rulerPlayheadRef,
    lanePlayheadRef,
    velocityPlayheadRef,
  } = useMidiEditorViewport(clip, stoppedTick, playhead, playing, barTicks);
  const laneHeight = (PITCH_HIGH - PITCH_LOW) * rowHeight;
  const velocityLaneHeight = 88;
  const laneWidth = visibleTicks * pixelsPerTick;
  const canvasWidth = LANE_LABEL_WIDTH + laneWidth;
  const snapTicks = snapGridTicks(snap, arrangement.timebase);
  const clipStartTick = clip?.startTick ?? 0;
  const placeTick = useCallback(
    (tick: number, free: boolean) => {
      if (free) return Math.max(0, Math.round(tick));
      if (snap === 'bar')
        return Math.max(0, snapToBar(clipStartTick + tick, arrangement.timebase) - clipStartTick);
      return snapClipTick(tick, clipStartTick, snapTicks);
    },
    [arrangement.timebase, clipStartTick, snap, snapTicks],
  );
  const gridStartTick = Math.max(0, Math.floor(visibleRange.start / pixelsPerTick));
  const gridEndTick = Math.min(visibleTicks, Math.ceil(visibleRange.end / pixelsPerTick));
  const barLineTicks = useMemo(
    () =>
      musicalGridTicks(
        clipStartTick + gridStartTick,
        clipStartTick + gridEndTick,
        'bar',
        arrangement.timebase,
      ).map((tick) => tick - clipStartTick),
    [arrangement.timebase, clipStartTick, gridEndTick, gridStartTick],
  );
  const showBeats = showsBeatGrid(beatTicks * pixelsPerTick);
  const beatLineTicks = useMemo(
    () =>
      showBeats
        ? musicalGridTicks(
            clipStartTick + gridStartTick,
            clipStartTick + gridEndTick,
            'beat',
            arrangement.timebase,
          ).map((tick) => tick - clipStartTick)
        : [],
    [arrangement.timebase, clipStartTick, gridEndTick, gridStartTick, showBeats],
  );
  const subdivisionLineTicks = useMemo(() => {
    if (snapTicks <= 0) return [];
    const pixelsPerSubdivision = snapTicks * pixelsPerTick;
    const stride = Math.max(1, Math.ceil(8 / Math.max(1, pixelsPerSubdivision)));
    const step = snapTicks * stride;
    return clipGridTicks(clipStartTick + gridStartTick, gridEndTick - gridStartTick, step)
      .map((tick) => tick + gridStartTick)
      .filter(
        (tick) =>
          (clipStartTick + tick) % beatTicks !== 0 && (clipStartTick + tick) % barTicks !== 0,
      );
  }, [barTicks, beatTicks, clipStartTick, gridEndTick, gridStartTick, pixelsPerTick, snapTicks]);
  const pitchRows = useMemo(
    () => Array.from({ length: PITCH_HIGH - PITCH_LOW }, (_, index) => PITCH_LOW + index).reverse(),
    [],
  );

  const sendMidi = useCallback(
    (trackId: TrackId, bytes: number[]) =>
      api.sendMidiToTrack(trackId, bytes).catch(logNativeError('sendMidiToTrack')),
    [api],
  );
  const panicMidi = useCallback(
    (trackId: TrackId) => api.panicMidiTrack(trackId).catch(logNativeError('panicMidiTrack')),
    [api],
  );
  const { previewNoteOn, previewNoteOff, auditionNote } = useMidiPreview({
    clipId,
    trackId: clip?.trackId ?? null,
    previewEnabled,
    previewAvailable: canPreview && runtimeReady && playable,
    velocity: lastUsedVelocity,
    timebase: arrangement.timebase,
    clipStartTick,
    onSendMidi: sendMidi,
    onPanicMidi: panicMidi,
  });
  const editing = useNoteEditing({
    clip,
    snap,
    snapTicks,
    beatTicks,
    timebase: arrangement.timebase,
    pixelsPerTick,
    rowHeight,
    velocity: lastUsedVelocity,
    onVelocityChange: setLastUsedVelocity,
    placeTick,
    playheadTickRef: playhead,
    auditionNote,
    onClearTransient: () => setMarquee(null),
  });
  const { dragging, handlePointerDown, suppressNoteClickRef, resetDrag } = useNoteDrag({
    clip,
    selectedNoteIds: editing.selectedNoteIdSet,
    pixelsPerTick,
    rowHeight,
    placeTick,
    editorRef,
    startGesture,
    setLastNoteLength: editing.setLastNoteLength,
    auditionNote,
    selectAddedNotes: editing.selectAddedNotes,
    onInsertNotes: editing.mutations.insertNotes,
    onUpdateNotes: editing.mutations.updateNotes,
    onUpdateNote: editing.mutations.updateNote,
  });

  useEffect(() => {
    if (!clipId) return;
    const frame = requestAnimationFrame(() => editorRef.current?.focus());
    return () => cancelAnimationFrame(frame);
  }, [clipId]);

  const { setSelectedNoteIds, setNoteContextMenu } = editing;
  useEffect(() => {
    startGesture.cancel();
    setSelectedNoteIds([]);
    resetDrag();
    setMarquee(null);
    setDrawPreview(null);
    setNoteContextMenu(null);
  }, [
    clipId,
    hasClip,
    hostGeneration,
    sessionId,
    startGesture,
    resetDrag,
    setSelectedNoteIds,
    setNoteContextMenu,
  ]);

  // While a drag is shown, the dragged note names where it lands: pitch and
  // start for a move, length for a resize.
  const draggedNote = dragging?.awaitingCanonical
    ? undefined
    : dragging?.previewNotes[dragging.noteId];
  const dragReadout = useMemo(
    () =>
      dragging && draggedNote
        ? {
            text:
              dragging.mode === 'move'
                ? `${midiNoteName(draggedNote.note)} · ${formatMusicalPosition(clipStartTick + draggedNote.startTick, arrangement.timebase)}`
                : formatMusicalLength(draggedNote.durationTicks, arrangement.timebase),
            style: {
              left: draggedNote.startTick * pixelsPerTick,
              top: Math.max(0, pitchRowTop(draggedNote.note, rowHeight) - 18),
            },
          }
        : null,
    [arrangement.timebase, clipStartTick, draggedNote, dragging, pixelsPerTick, rowHeight],
  );

  if (!clip) {
    return (
      <div className={styles.empty} aria-label="MIDI Editor">
        No MIDI clip to edit. Double-click an Instrument track lane to create one.
      </div>
    );
  }

  const notes = editing.notes;

  return (
    <div
      ref={editorRef}
      className={styles.editor}
      style={trackColor ? ({ '--track-color': trackColor } as CSSProperties) : undefined}
      aria-label="MIDI Editor"
      data-midi-editor-clip-id={clipId}
      tabIndex={0}
      onKeyDown={editing.handleEditorKeyDown}
      onPointerDown={(event) => {
        if (!(event.target as HTMLElement).closest('button, input, select')) {
          editorRef.current?.focus();
        }
      }}
    >
      <MidiEditorToolbar
        clipName={clip.name}
        tool={tool}
        onToolChange={setTool}
        snap={snap}
        onSnapChange={setSnap}
        snapTicks={snapTicks}
        hasQuantizeTargets={editing.quantizeTargets.length > 0}
        hasSelectedNotes={editing.selectedNotes.length > 0}
        hasSelectedIds={editing.selectedNoteIds.length > 0}
        onQuantize={editing.runQuantize}
        velocityDraft={editing.velocityDraft}
        onVelocityChange={editing.handleVelocityChange}
        onVelocityCommit={editing.commitVelocity}
        previewEnabled={previewEnabled}
        previewAvailable={runtimeReady && playable}
        onTogglePreview={canPreview ? () => setPreviewEnabled((enabled) => !enabled) : undefined}
        ghostsVisible={ghostsVisible}
        onToggleGhosts={() => setGhostsVisible((visible) => !visible)}
        onTimeZoom={stepHorizontalZoom}
        onPitchZoom={stepVerticalZoom}
      />
      <div className={styles.editorSurface}>
        <div className={styles.rulerViewport}>
          <div className={styles.laneLabel} />
          <div ref={rulerContentRef} className={styles.rulerContent} style={{ width: laneWidth }}>
            <MidiEditorRuler
              timebase={arrangement.timebase}
              clipStartTick={clip.startTick}
              visibleTicks={visibleTicks}
              pixelsPerTick={pixelsPerTick}
              playheadRef={rulerPlayheadRef}
              onSeek={(tick) => void seek(tick)}
            />
          </div>
        </div>
        <div ref={laneViewportRef} className={styles.laneViewport} data-midi-pitch-viewport>
          <div ref={rollRef} className={styles.roll} style={{ width: canvasWidth }}>
            <PianoKeyboard
              pitches={pitchRows}
              rowHeight={rowHeight}
              laneHeight={laneHeight}
              instrumentSettings={instrumentSettings}
              preview={canPreview ? { noteOn: previewNoteOn, noteOff: previewNoteOff } : null}
            />
            <NoteLane
              clip={clip}
              laneHeight={laneHeight}
              laneWidth={laneWidth}
              pixelsPerTick={pixelsPerTick}
              rowHeight={rowHeight}
              visibleRange={visibleRange}
              onHoverPitch={setHoverPitch}
              tool={tool}
              setNoteContextMenu={editing.setNoteContextMenu}
              editorRef={editorRef}
              setDrawPreview={setDrawPreview}
              setMarquee={setMarquee}
              setSelectedNoteIds={editing.setSelectedNoteIds}
              selectedNoteIds={editing.selectedNoteIdSet}
              placeTick={placeTick}
              newNoteLength={editing.newNoteLength}
              addNoteAt={editing.addNoteAt}
              startGesture={startGesture}
              marquee={marquee}
              drawPreview={drawPreview}
              lanePlayheadRef={lanePlayheadRef}
              barLineTicks={barLineTicks}
              beatLineTicks={beatLineTicks}
              subdivisionLineTicks={subdivisionLineTicks}
              ghostNotes={ghostNotes}
              pitchRows={pitchRows}
              notes={notes}
              dragging={dragging}
              warnedNoteIds={warnedNoteIds}
              highlightedNoteIds={highlightedNoteIds}
              changeBeforeNotes={changeBeforeNotes}
              handlePointerDown={handlePointerDown}
              suppressNoteClickRef={suppressNoteClickRef}
              dragReadout={dragReadout}
            />
          </div>
        </div>
        <div className={styles.velocityViewport} data-midi-velocity-viewport>
          <div className={styles.velocityRow} style={{ width: canvasWidth }}>
            <div className={styles.laneLabel}>Vel</div>
            <div
              ref={velocityContentRef}
              className={styles.velocityContent}
              style={{ width: laneWidth }}
            >
              <MidiVelocityLane
                editScope={`${hostGeneration}:${sessionId}:${clip.id}`}
                notes={notes}
                selectedNoteIds={editing.selectedNoteIdSet}
                visibleTicks={visibleTicks}
                visibleRange={visibleRange}
                pixelsPerTick={pixelsPerTick}
                barLineTicks={barLineTicks}
                beatLineTicks={beatLineTicks}
                height={velocityLaneHeight}
                playheadRef={velocityPlayheadRef}
                clipId={clip.id}
                onSelectNoteIds={editing.setSelectedNoteIds}
                onUpdateNotes={editing.mutations.updateNotes}
                onFocus={() => editorRef.current?.focus()}
                onVelocityChange={setLastUsedVelocity}
              />
            </div>
          </div>
        </div>
      </div>
      {editing.noteContextMenu && editing.noteContextItems.length > 0 && (
        <ContextMenu
          x={editing.noteContextMenu.x}
          y={editing.noteContextMenu.y}
          items={editing.noteContextItems}
          onClose={() => editing.setNoteContextMenu(null)}
        />
      )}
    </div>
  );
});
