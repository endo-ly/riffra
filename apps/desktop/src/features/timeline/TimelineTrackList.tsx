import { Fragment, useCallback, useMemo, useState } from 'react';
import { useShallow } from 'zustand/react/shallow';
import type { AudioAnalysis, AutomationTarget, ClipId, MidiClip, TrackId } from '@/model/generated';
import type { TrackClips } from '@/model/session-read-model';
import {
  useActiveSession,
  useActiveSessionSnapshot,
  useMirror,
  useSessionActions,
  useSessionApi,
  useSessionSnapshot,
  useView,
  type ChangeHighlight,
} from '@/session';
import { AutomationLaneEditor } from './AutomationLaneEditor';
import { TimelineTrack } from './TimelineTrack';
import { clipIdsByTrack, type TrackSize } from '@/features/timeline/model/timeline-layout';
import { useStableByTrack } from '@/features/timeline/hooks/useStableByTrack';
import { isBrowserItemDrag } from '@/shared/browser-drag';
import type { useTimelineDrop } from '@/features/timeline/hooks/useTimelineDrop';
import type { useTimelineEditor } from '@/features/timeline/hooks/useTimelineEditor';
import type { useTimelineContextMenus } from '@/features/timeline/hooks/useTimelineContextMenus';
import type { useTimelineTrackOperations } from '@/features/timeline/hooks/useTimelineTrackOperations';
import styles from './TimelineView.module.css';

interface TimelineTrackListProps {
  editor: ReturnType<typeof useTimelineEditor>;
  menus: ReturnType<typeof useTimelineContextMenus>;
  trackOperations: ReturnType<typeof useTimelineTrackOperations>;
  drop: ReturnType<typeof useTimelineDrop>;
  clearSelectedRange(): void;
  analyses: Record<string, AudioAnalysis | null>;
  pixelsPerTick: number;
  timelineWidth: number;
  previewScope: string;
  previewAutomation(target: AutomationTarget, value: number | null, token: number): Promise<void>;
  trackSizes: Partial<Record<TrackId, TrackSize>>;
  changeHighlight?: ChangeHighlight | null;
  onSetTrackSize(trackId: TrackId, size: TrackSize): void;
  onOpenDevices(trackId: TrackId): void;
}
const NO_CLIPS: TrackClips = { audio: [], midi: [] };
const NO_CLIP_IDS: ClipId[] = [];
const NO_CLIP_ID_SET: ReadonlySet<ClipId> = new Set();
const NO_ANALYSES: Record<string, AudioAnalysis | null> = {};

/** Track rows, automation lanes, and the two drop regions of the arrangement. */
export function TimelineTrackList(props: TimelineTrackListProps) {
  const { editor, trackOperations, drop } = props;
  const api = useSessionApi();
  const snapshot = useSessionSnapshot();
  const activeSession = useActiveSessionSnapshot();
  const { canonical, session, readModel } = useActiveSession();
  const { arrangement } = session;
  const { work } = canonical;
  const selection = useView((view) => view.workspace.selection);
  const focusedTrackId = useView((view) => view.workspace.focusedTrackId);
  const automation = useView((view) => view.workspace.automation);
  const {
    setSelection,
    openMidiEditor,
    keepMidiClipVisible,
    openAutomation,
    closeTrackAutomation,
    closeMixerAutomation,
  } = useSessionActions().workspace;
  const automationWarnings = useMirror(
    useShallow((mirror) => mirror.audioStatus.diagnostics.automationWarnings),
  );
  const [emptyDragOver, setEmptyDragOver] = useState(false);
  const [newTrackDragOver, setNewTrackDragOver] = useState(false);
  const { sessionId } = session;
  const { timebase } = arrangement;
  const { clipsByTrack } = readModel;
  const { pixelsPerTick, timelineWidth, analyses } = props;
  const unavailableClipIds = useMirror(
    (mirror) => mirror.runtimeProjection.activeDiagnostics?.unavailableClipIds ?? NO_CLIP_IDS,
  );
  const selectedClipIds = selection.kind === 'clips' ? selection.clipIds : NO_CLIP_IDS;
  const selectedByTrack = useStableByTrack(
    useMemo(() => clipIdsByTrack(selectedClipIds, clipsByTrack), [clipsByTrack, selectedClipIds]),
  );
  const unavailableByTrack = useStableByTrack(
    useMemo(
      () => clipIdsByTrack(unavailableClipIds, clipsByTrack),
      [clipsByTrack, unavailableClipIds],
    ),
  );
  const analysesByTrack = useStableByTrack(
    useMemo(
      () =>
        new Map(
          [...clipsByTrack].map(([trackId, { audio }]) => [
            trackId,
            Object.fromEntries(audio.map(({ assetId }) => [assetId, analyses[assetId] ?? null])),
          ]),
        ),
      [analyses, clipsByTrack],
    ),
  );
  const soloActive = arrangement.tracks.some((track) => work.tracks[track.id]?.solo);
  const { clearSelectedRange } = props;
  const { commit, selectClip } = editor;
  const { createEmptyMidiClip } = trackOperations;
  const handleSelectClip = useCallback(
    (clipId: ClipId, append = false) => {
      clearSelectedRange();
      selectClip(clipId, append);
      if (
        !append &&
        activeSession().readModel.midiClipsById.has(clipId) &&
        snapshot().view.workspace.lower.view === 'midiEditor'
      ) {
        keepMidiClipVisible(clipId);
      }
    },
    [activeSession, clearSelectedRange, keepMidiClipVisible, selectClip, snapshot],
  );
  const handleOpenMidiEditor = useCallback(
    (clip: MidiClip) => openMidiEditor(clip.id),
    [openMidiEditor],
  );
  const selectTrack = useCallback(
    (trackId: TrackId) => {
      clearSelectedRange();
      setSelection({ kind: 'track', trackId });
    },
    [clearSelectedRange, setSelection],
  );
  const createClipOnLane = useCallback(
    (event: React.MouseEvent, trackId: TrackId, tick: number) => {
      event.preventDefault();
      void createEmptyMidiClip(trackId, tick);
    },
    [createEmptyMidiClip],
  );
  const renameTrack = useCallback(
    (trackId: TrackId, name: string) => void commit(api.updateTrack(trackId, { name })),
    [api, commit],
  );
  const duplicateTrack = useCallback(
    (trackId: TrackId) => void commit(api.duplicateTrack(trackId)),
    [api, commit],
  );

  const acceptsDrop = (event: React.DragEvent<HTMLDivElement>) =>
    isBrowserItemDrag(event) || drop.isOsFileDrag(event);

  const automationLane = (target: AutomationTarget, onClose: () => void) => (
    <AutomationLaneEditor
      warnings={automationWarnings}
      session={session}
      target={target}
      timelineWidth={timelineWidth}
      pixelsPerTick={pixelsPerTick}
      previewScope={props.previewScope}
      snapTick={editor.snapTick}
      onPreview={props.previewAutomation}
      onTarget={openAutomation}
      onClose={onClose}
      onCommit={(target_, interpolation, points) =>
        commit(api.setAutomation(target_, interpolation, points))
      }
    />
  );

  return (
    <>
      {arrangement.tracks.length === 0 ? (
        <div
          className={`${styles.empty} ${emptyDragOver ? styles.emptyDragOver : ''}`}
          onDragOver={(event) => {
            if (!acceptsDrop(event)) return;
            event.preventDefault();
            event.dataTransfer.dropEffect = 'copy';
          }}
          onDragEnter={() => setEmptyDragOver(true)}
          onDragLeave={(event) => {
            if (!event.currentTarget.contains(event.relatedTarget as Node)) setEmptyDragOver(false);
          }}
          onDrop={(event) => {
            setEmptyDragOver(false);
            drop.handleDrop(event);
          }}
        >
          <span className={styles.emptyIcon}>≋</span>
          <strong>Start arranging</strong>
          <div className={styles.emptyActions}>
            <button onClick={() => void trackOperations.addTrack('audio')}>
              ＋ Add Audio Track
            </button>
            <button onClick={() => void trackOperations.addTrack('instrument')}>
              ＋ Add Instrument Track
            </button>
          </div>
        </div>
      ) : (
        arrangement.tracks.map((track, trackIndex) => {
          const automationTarget = automation.trackTargets[track.id];
          return (
            <Fragment key={track.id}>
              <TimelineTrack
                sessionId={sessionId}
                track={track}
                soloActive={soloActive}
                trackIndex={trackIndex}
                clips={clipsByTrack.get(track.id) ?? NO_CLIPS}
                timebase={timebase}
                analyses={analysesByTrack.get(track.id) ?? NO_ANALYSES}
                selectedClipIds={selectedByTrack.get(track.id) ?? NO_CLIP_ID_SET}
                unavailableClipIds={unavailableByTrack.get(track.id) ?? NO_CLIP_ID_SET}
                selected={selection.kind === 'track' && selection.trackId === track.id}
                focused={focusedTrackId === track.id}
                onSelectTrack={selectTrack}
                timelineWidth={timelineWidth}
                pixelsPerTick={pixelsPerTick}
                trackSize={props.trackSizes[track.id] ?? 'normal'}
                changeHighlightRange={
                  props.changeHighlight?.trackId === track.id
                    ? props.changeHighlight.range
                    : undefined
                }
                onCommit={commit}
                onDrop={drop.handleDrop}
                onContextMenu={props.menus.openTrackAreaContextMenu}
                onDoubleClickLane={track.kind === 'instrument' ? createClipOnLane : undefined}
                onMove={editor.beginMove}
                onMoveMidi={editor.beginMidiMove}
                onTrimMidi={editor.beginMidiTrim}
                onSelect={handleSelectClip}
                onTrim={editor.beginTrim}
                onFade={editor.beginFade}
                onOpenMidiEditor={handleOpenMidiEditor}
                onAudioClipContextMenu={props.menus.openAudioClipContextMenu}
                onMidiClipContextMenu={props.menus.openMidiClipContextMenu}
                onRename={renameTrack}
                onDuplicate={duplicateTrack}
                onDelete={trackOperations.deleteTrack}
                onOpenDevices={props.onOpenDevices}
                onReorder={trackOperations.reorderTrack}
                onSetTrackSize={props.onSetTrackSize}
              />
              {automationTarget &&
                automationLane(automationTarget, () => closeTrackAutomation(track.id))}
            </Fragment>
          );
        })
      )}
      {automation.mixerTarget && automationLane(automation.mixerTarget, closeMixerAutomation)}
      {arrangement.tracks.length > 0 && (
        <div
          className={`${styles.newTrackDrop} ${newTrackDragOver ? styles.newTrackDropActive : ''}`}
          onDragOver={(event) => {
            if (!acceptsDrop(event)) return;
            event.preventDefault();
            event.dataTransfer.dropEffect = 'copy';
          }}
          onDragEnter={() => setNewTrackDragOver(true)}
          onDragLeave={(event) => {
            if (!event.currentTarget.contains(event.relatedTarget as Node))
              setNewTrackDragOver(false);
          }}
          onDrop={(event) => {
            setNewTrackDragOver(false);
            drop.handleDrop(event);
          }}
        >
          {newTrackDragOver && <span>Drop to add to the Arrangement</span>}
        </div>
      )}
    </>
  );
}
