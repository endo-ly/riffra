import {
  useCallback,
  useEffect,
  useMemo,
  useState,
  type CSSProperties,
  type ReactNode,
} from 'react';
import type { AutomationTarget, TrackId } from '@/model/generated';
import {
  useActiveSession,
  useChangeHighlight,
  useMirror,
  useSessionActions,
  useSessionApi,
  useSessionSnapshot,
  useView,
} from '@/session';
import { TimelineRuler } from './TimelineRuler';
import { TimelineToolbar } from './TimelineToolbar';
import { TimelineTrackList } from './TimelineTrackList';
import { TimelineOverlays } from './TimelineOverlays';
import { RecordingPreview } from './RecordingPreview';
import { TimelinePlayhead } from './TimelinePlayhead';
import { formatMusicalPosition } from '@/model/time-format';
import {
  timelineGridBackground,
  timelineLengthTicks,
  TRACK_HEADER_WIDTH,
  type TimelineTool,
  type TrackSize,
} from '@/features/timeline/model/timeline-layout';
import type { SnapGrid } from '@/model/clip-grid';
import { useTimelineEditor } from '@/features/timeline/hooks/useTimelineEditor';
import { useTimelineRulerController } from '@/features/timeline/hooks/useTimelineRulerController';
import { useTimelineViewport } from '@/features/timeline/hooks/useTimelineViewport';
import { useTimelineContextMenus } from '@/features/timeline/hooks/useTimelineContextMenus';
import { useTimelineDrop } from '@/features/timeline/hooks/useTimelineDrop';
import { useTimelineShortcuts } from '@/features/timeline/hooks/useTimelineShortcuts';
import { useTimelineTrackOperations } from '@/features/timeline/hooks/useTimelineTrackOperations';
import { useWaveformAnalyses } from '@/features/timeline/hooks/useWaveformAnalyses';
import styles from './TimelineView.module.css';

interface TimelineViewProps {
  /** Toolbar element drawn after the toggles, e.g. the toggle of the Workspace's live input. */
  toolbarAccessory?: ReactNode;
}

export function TimelineView({ toolbarAccessory }: TimelineViewProps) {
  const api = useSessionApi();
  const snapshot = useSessionSnapshot();
  const { canonical, session } = useActiveSession();
  const { work } = canonical;
  const selection = useView((view) => view.workspace.selection);
  const trackTargets = useView((view) => view.workspace.automation.trackTargets);
  const browserOpen = useView((view) => view.workspace.browserOpen);
  const inspectorOpen = useView((view) => view.workspace.inspectorOpen);
  const { workspace, transport } = useSessionActions();
  const {
    setSelection,
    toggleBrowser,
    toggleInspector,
    openMidiEditor,
    toggleTrackAutomation,
    openDevices,
  } = workspace;
  const { playhead } = transport;
  const hostGeneration = useMirror((mirror) => mirror.hostScope.hostGeneration);
  const [tool, setTool] = useState<TimelineTool>('select');
  const [snap, setSnap] = useState<SnapGrid>('1/16');
  const [trackSizes, setTrackSizes] = useState<Partial<Record<TrackId, TrackSize>>>({});
  const [rulerMode, setRulerMode] = useState<'bars' | 'time'>('bars');
  const { arrangement } = session;
  const { timebase } = arrangement;
  const previewScope = `${hostGeneration}:${session.sessionId}`;
  const previewAutomation = useCallback(
    (target: AutomationTarget, value: number | null, token: number): Promise<void> => {
      if (value !== null && snapshot().mirror.transportStatus?.state !== 'playing')
        return Promise.resolve();
      return api.previewAutomationValue(target, value, token).catch(() => undefined);
    },
    [api, snapshot],
  );
  const { scrollerRef, rulerRef, zoom, pixelsPerTick, applyZoom, zoomToRange } =
    useTimelineViewport({ timebase, displayTickRef: playhead });
  const analyses = useWaveformAnalyses(arrangement.audioClips);
  const timelineTicks = useMemo(
    () => timelineLengthTicks(arrangement, work, timebase),
    [arrangement, timebase, work],
  );
  const timelineWidth = timelineTicks * pixelsPerTick;
  const gridBackground = useMemo(
    () => timelineGridBackground(timebase, pixelsPerTick),
    [timebase, pixelsPerTick],
  );
  const returnToSelectTool = useCallback(() => setTool('select'), []);
  const editor = useTimelineEditor({
    tool,
    snap,
    pixelsPerTick,
    displayTickRef: playhead,
    onSplitToolUsed: returnToSelectTool,
  });
  const drop = useTimelineDrop({
    commit: editor.commit,
    pixelsPerTick,
    snapTick: editor.snapTick,
  });
  const selectedTrackId = selection.kind === 'track' ? selection.trackId : null;
  const ruler = useTimelineRulerController({
    arrangement,
    work,
    commit: editor.commit,
    snapTick: editor.snapTick,
    pixelsPerTick,
    displayTickRef: playhead,
    selectedClipCount: selection.kind === 'clips' ? selection.clipIds.length : 0,
  });
  const { clearSelectedRange, clearTimeSelection, handleKeyboard: handleRulerKeyboard } = ruler;
  // Selecting Tracks or Clips anywhere, including the Inspector and the Mixer,
  // releases the Loop and Punch range selection the ruler holds.
  useEffect(() => {
    clearSelectedRange();
  }, [selection, clearSelectedRange]);
  useTimelineShortcuts({
    handleRulerKeyboard,
    handleEditorKeyboard: editor.handleKeyboard,
    timeSelection: ruler.timeSelection,
    arrangement,
    timebase,
    zoomToRange,
  });
  const trackOperations = useTimelineTrackOperations({
    snapTick: editor.snapTick,
    timeSelection: ruler.timeSelection,
    clearTimeSelection,
  });
  const openTrackDevices = useCallback(
    (trackId: TrackId) => {
      setSelection({ kind: 'track', trackId });
      openDevices();
    },
    [openDevices, setSelection],
  );
  const setTrackSize = useCallback(
    (trackId: TrackId, size: TrackSize) =>
      setTrackSizes((value) => ({ ...value, [trackId]: size })),
    [],
  );
  const menus = useTimelineContextMenus({
    work,
    editor,
    ruler,
    openMidiEditor,
    snap,
    displayTickRef: playhead,
    onOpenDevices: openTrackDevices,
    addTrack: trackOperations.addTrack,
    deleteTrack: trackOperations.deleteTrack,
    createEmptyMidiClip: trackOperations.createEmptyMidiClip,
  });
  const automationOpen = selectedTrackId !== null && Boolean(trackTargets[selectedTrackId]);
  const changeHighlight = useChangeHighlight();

  return (
    <>
      <TimelineToolbar
        tool={tool}
        snap={snap}
        zoom={zoom}
        rulerMode={rulerMode}
        onTool={setTool}
        onSnap={setSnap}
        onZoom={applyZoom}
        onRulerMode={setRulerMode}
        automationAvailable={selectedTrackId !== null}
        automationOpen={automationOpen}
        onToggleAutomation={() => {
          if (selectedTrackId) toggleTrackAutomation(selectedTrackId);
        }}
        browserOpen={browserOpen}
        onToggleBrowser={toggleBrowser}
        inspectorOpen={inspectorOpen}
        onToggleInspector={toggleInspector}
        accessory={toolbarAccessory}
      />

      <TimelineOverlays
        ruler={ruler}
        contextMenu={menus.contextMenu}
        onCloseContextMenu={menus.closeContextMenu}
        confirmRequest={trackOperations.confirmRequest}
        onDismissConfirm={trackOperations.dismissConfirm}
      />

      <div
        ref={scrollerRef}
        className={styles.scroller}
        onWheel={(event) => {
          if (!event.ctrlKey) return;
          event.preventDefault();
          applyZoom(zoom * (event.deltaY > 0 ? 0.9 : 1.1), event.clientX);
        }}
      >
        <div
          data-arrange-timeline
          className={styles.timeline}
          style={{ width: TRACK_HEADER_WIDTH + timelineWidth }}
          onDragEnterCapture={drop.refuseOsFile}
          onDragOverCapture={drop.refuseOsFile}
          onDropCapture={drop.refuseOsFile}
          onPointerDown={editor.beginMarquee}
          onContextMenu={(event) => {
            if (event.target !== event.currentTarget) return;
            menus.openTrackAreaContextMenu(event, null);
          }}
        >
          <TimelineRuler
            timebase={timebase}
            timelineTicks={timelineTicks}
            timelineWidth={timelineWidth}
            pixelsPerTick={pixelsPerTick}
            mode={rulerMode}
            rulerRef={rulerRef}
            loopRange={ruler.loopPreview ?? work.loopRange}
            punchRange={ruler.punch?.range}
            markers={work.markers}
            selectedMarkerId={ruler.selectedMarkerId}
            selectedRange={ruler.selectedRange}
            timeSelection={ruler.timeSelection}
            changeHighlightRange={
              changeHighlight && changeHighlight.trackId === null ? changeHighlight.range : null
            }
            onPointerDown={ruler.seekFromRuler}
            onLoopHandle={ruler.dragLoopHandle}
            onPunchHandle={ruler.punch?.dragHandle}
            onSelectRange={ruler.selectRange}
            onRulerContextMenu={menus.openRulerContextMenu}
            onRangeContextMenu={menus.openRangeContextMenu}
            onMarkerContextMenu={menus.openMarkerContextMenu}
            onAddMarker={ruler.addMarkerAt}
            onMoveMarker={ruler.moveMarker}
            onRenameMarker={ruler.renameMarker}
            onRemoveMarker={ruler.removeMarker}
            onSelectMarker={ruler.selectMarker}
          />

          <div
            data-timeline-grid
            aria-hidden="true"
            className={styles.timelineGrid}
            style={{ width: timelineWidth, backgroundImage: gridBackground } as CSSProperties}
          />
          <RecordingPreview pixelsPerTick={pixelsPerTick} tracks={arrangement.tracks} />
          <TimelinePlayhead pixelsPerTick={pixelsPerTick} />
          {ruler.timeSelection && (
            <div
              data-time-selection-chip
              className={styles.selectionChip}
              style={{
                left:
                  TRACK_HEADER_WIDTH +
                  ((ruler.timeSelection.startTick + ruler.timeSelection.endTick) / 2) *
                    pixelsPerTick,
              }}
            >
              <span>
                {formatMusicalPosition(ruler.timeSelection.startTick, timebase)} →{' '}
                {formatMusicalPosition(ruler.timeSelection.endTick, timebase)}
              </span>
              <button onClick={ruler.setLoopToSelection}>Set Loop</button>
              {ruler.punch && <button onClick={ruler.punch.setToSelection}>Set Punch</button>}
            </div>
          )}
          <div ref={editor.snapGuideRef} className={styles.snapGuide} />
          <div ref={editor.marqueeRef} className={styles.marquee} />

          <TimelineTrackList
            editor={editor}
            menus={menus}
            trackOperations={trackOperations}
            drop={drop}
            clearSelectedRange={clearSelectedRange}
            analyses={analyses}
            pixelsPerTick={pixelsPerTick}
            timelineWidth={timelineWidth}
            previewScope={previewScope}
            previewAutomation={previewAutomation}
            trackSizes={trackSizes}
            changeHighlight={changeHighlight}
            onSetTrackSize={setTrackSize}
            onOpenDevices={openTrackDevices}
          />
        </div>
      </div>
    </>
  );
}
