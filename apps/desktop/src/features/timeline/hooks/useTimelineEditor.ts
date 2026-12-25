import { snapToBar } from '@/model/timebase';
import { useCallback, useRef, useState, type MutableRefObject } from 'react';
import type { ClientCanonicalState, ClipId } from '@/model/generated';
import { type TimelineTool, TRACK_HEADER_WIDTH } from '@/features/timeline/model/timeline-layout';
import { timelineObjectEndTick } from '@/model/clip-time';
import { snapGridTicks, type SnapGrid } from '@/model/clip-grid';
import { isEditableTypingTarget } from '@/shared/input';
import { idsInClientRect } from '@/shared/rect-selection';
import { usePointerGesture } from '@/shared/hooks/usePointerGesture';
import { useClipInteractions } from './useClipInteractions';
import {
  useActiveSessionSnapshot,
  useSessionActions,
  useSessionApi,
  useSessionCommand,
  useSessionSnapshot,
  useView,
  type SessionCommit,
} from '@/session';
import { notify } from '@/shared/notify';
import { asClipId } from '@/model/ids';
export type EditorCommit = SessionCommit;

interface UseTimelineEditorOptions {
  tool: TimelineTool;
  snap: SnapGrid;
  pixelsPerTick: number;
  displayTickRef: MutableRefObject<number>;
  onSplitToolUsed?: () => void;
}

/** Reads the ticks a drag snaps to, collecting them once per canonical state. */
function snapEdgeReader() {
  let source: ClientCanonicalState | null = null;
  let edges: readonly number[] = [];
  return (canonical: ClientCanonicalState) => {
    if (canonical === source) return edges;
    const { work } = canonical;
    const { audioClips, midiClips, timebase } = canonical.session.arrangement;
    source = canonical;
    edges = [
      ...[...audioClips, ...midiClips].flatMap((clip) => [
        clip.startTick,
        timelineObjectEndTick(clip, timebase),
      ]),
      ...work.markers.map((marker) => marker.tick),
      work.loopRange.startTick,
      work.loopRange.endTick,
      ...(work.punchRange ? [work.punchRange.startTick, work.punchRange.endTick] : []),
    ];
    return edges;
  };
}

export function useTimelineEditor(options: UseTimelineEditorOptions) {
  const { tool, snap, pixelsPerTick, displayTickRef } = options;
  const api = useSessionApi();
  const snapshot = useSessionSnapshot();
  const activeSession = useActiveSessionSnapshot();
  const selection = useView((view) => view.workspace.selection);
  const { setSelection } = useSessionActions().workspace;
  const readSelectedClipIds = useCallback((): readonly ClipId[] => {
    const { selection: current } = snapshot().view.workspace;
    return current.kind === 'clips' ? current.clipIds : [];
  }, [snapshot]);
  const setSelectedClipIds = useCallback(
    (ids: ClipId[]) =>
      setSelection(ids.length ? { kind: 'clips', clipIds: ids } : { kind: 'none' }),
    [setSelection],
  );
  const sessionCommit = useSessionCommand(JSON.stringify(selection));
  const startGesture = usePointerGesture();
  const commit: EditorCommit = sessionCommit;
  // The snap guide and the marquee follow a gesture frame by frame, so they are
  // written straight to the DOM.
  const snapGuideRef = useRef<HTMLDivElement>(null);
  const marqueeRef = useRef<HTMLDivElement>(null);
  const setSnapGuide = useCallback(
    (tick: number | null) => {
      const element = snapGuideRef.current;
      if (!element) return;
      element.style.display = tick === null ? 'none' : 'block';
      if (tick !== null)
        element.style.transform = `translate3d(${TRACK_HEADER_WIDTH + tick * pixelsPerTick}px, 0, 0)`;
    },
    [pixelsPerTick],
  );
  const drawMarquee = (
    rect: { left: number; top: number; width: number; height: number } | null,
  ) => {
    const element = marqueeRef.current;
    if (!element) return;
    if (!rect) {
      element.style.display = 'none';
      return;
    }
    element.style.display = 'block';
    element.style.transform = `translate3d(${rect.left}px, ${rect.top}px, 0)`;
    element.style.width = `${rect.width}px`;
    element.style.height = `${rect.height}px`;
  };
  const clipboardRef = useRef<{ audioIds: ClipId[]; midiIds: ClipId[] }>({
    audioIds: [],
    midiIds: [],
  });
  const [snapEdges] = useState(snapEdgeReader);
  const snapTick = useCallback(
    (raw: number, temporaryOff = false) => {
      if (temporaryOff || snap === 'off') return Math.max(0, Math.round(raw));
      const { canonical, session } = activeSession();
      const { timebase } = session.arrangement;
      const step = snapGridTicks(snap, timebase);
      let result = snap === 'bar' ? snapToBar(raw, timebase) : Math.round(raw / step) * step;
      const threshold = 8 / pixelsPerTick;
      for (const edge of snapEdges(canonical)) {
        if (Math.abs(edge - raw) < threshold && Math.abs(edge - raw) < Math.abs(result - raw)) {
          result = edge;
        }
      }
      return Math.max(0, Math.round(result));
    },
    [activeSession, pixelsPerTick, snap, snapEdges],
  );

  const clipInteractions = useClipInteractions({
    readSelectedClipIds,
    setSelectedClipIds,
    tool,
    pixelsPerTick,
    snapTick,
    commit,
    setSnapGuide,
    onSplitToolUsed: options.onSplitToolUsed,
  });
  const { splitClip, splitMidiClip } = clipInteractions;
  const { pasteTimelineClips, removeTimelineClips } = api;

  const selectClip = useCallback(
    (clipId: ClipId, append = false) => {
      const selectedClipIds = readSelectedClipIds();
      setSelectedClipIds(
        append
          ? selectedClipIds.includes(clipId)
            ? selectedClipIds.filter((id) => id !== clipId)
            : [...selectedClipIds, clipId]
          : [clipId],
      );
    },
    [readSelectedClipIds, setSelectedClipIds],
  );

  const beginMarquee = (event: React.PointerEvent<HTMLDivElement>) => {
    if (
      tool !== 'select' ||
      (event.target as HTMLElement).closest(
        'button, aside, [data-clip-handle], [data-arrange-ruler]',
      )
    ) {
      return;
    }
    const timeline = event.currentTarget;
    const bounds = timeline.getBoundingClientRect();
    const originX = event.clientX;
    const originY = event.clientY;
    const move = (pointer: PointerEvent) =>
      drawMarquee({
        left: Math.min(originX, pointer.clientX) - bounds.left,
        top: Math.min(originY, pointer.clientY) - bounds.top,
        width: Math.abs(pointer.clientX - originX),
        height: Math.abs(pointer.clientY - originY),
      });
    const finish = (pointer: PointerEvent) => {
      const nextIds = idsInClientRect(
        timeline,
        '[data-clip-id]',
        (element) => (element.dataset.clipId ? asClipId(element.dataset.clipId) : undefined),
        {
          left: Math.min(originX, pointer.clientX),
          right: Math.max(originX, pointer.clientX),
          top: Math.min(originY, pointer.clientY),
          bottom: Math.max(originY, pointer.clientY),
        },
      );
      setSelectedClipIds(
        event.ctrlKey ? [...new Set([...readSelectedClipIds(), ...nextIds])] : nextIds,
      );
      drawMarquee(null);
    };
    startGesture(event, {
      onMove: move,
      onEnd: finish,
      onCancel: () => drawMarquee(null),
    });
  };

  /** Handles clip editing keys; returns whether the key belonged to the timeline. */
  const handleKeyboard = useCallback(
    (event: KeyboardEvent) => {
      const key = event.key.toLowerCase();
      if (isEditableTypingTarget(event.target)) return false;
      const { arrangement } = activeSession().session;
      const selectedClipIds = readSelectedClipIds();
      if (event.ctrlKey && key === 'a') {
        event.preventDefault();
        setSelectedClipIds([
          ...arrangement.audioClips.map((clip) => clip.id),
          ...arrangement.midiClips.map((clip) => clip.id),
        ]);
      } else if (event.ctrlKey && key === 'c' && selectedClipIds.length) {
        event.preventDefault();
        clipboardRef.current = {
          audioIds: arrangement.audioClips
            .filter((clip) => selectedClipIds.includes(clip.id))
            .map((clip) => clip.id),
          midiIds: arrangement.midiClips
            .filter((clip) => selectedClipIds.includes(clip.id))
            .map((clip) => clip.id),
        };
        notify.success(
          `${selectedClipIds.length} clip${selectedClipIds.length === 1 ? '' : 's'} copied`,
        );
      } else if (
        event.ctrlKey &&
        key === 'v' &&
        (clipboardRef.current.audioIds.length || clipboardRef.current.midiIds.length)
      ) {
        event.preventDefault();
        void commit(
          pasteTimelineClips(
            clipboardRef.current.audioIds,
            clipboardRef.current.midiIds,
            snapTick(displayTickRef.current),
          ),
        ).then((next) => {
          if (next)
            setSelectedClipIds(
              [
                ...(next.createdEntityIds.audioClips ?? []),
                ...(next.createdEntityIds.midiClips ?? []),
              ].map(asClipId),
            );
        });
      } else if (event.ctrlKey && key === 'd' && selectedClipIds.length) {
        event.preventDefault();
        const clips = [...arrangement.audioClips, ...arrangement.midiClips].filter((clip) =>
          selectedClipIds.includes(clip.id),
        );
        const target = Math.max(
          ...clips.map((clip) => timelineObjectEndTick(clip, arrangement.timebase)),
        );
        void commit(
          pasteTimelineClips(
            arrangement.audioClips
              .filter((clip) => selectedClipIds.includes(clip.id))
              .map((clip) => clip.id),
            arrangement.midiClips
              .filter((clip) => selectedClipIds.includes(clip.id))
              .map((clip) => clip.id),
            target,
          ),
        );
      } else if (selectedClipIds.length && event.ctrlKey && key === 'e') {
        event.preventDefault();
        const audioTargets = arrangement.audioClips.filter((clip) =>
          selectedClipIds.includes(clip.id),
        );
        const midiTargets = arrangement.midiClips.filter((clip) =>
          selectedClipIds.includes(clip.id),
        );
        for (const clip of audioTargets) void splitClip(clip, displayTickRef.current);
        for (const clip of midiTargets) void splitMidiClip(clip, displayTickRef.current);
      } else if (selectedClipIds.length && event.key === 'Delete') {
        event.preventDefault();
        void commit(
          removeTimelineClips(
            arrangement.audioClips
              .filter((clip) => selectedClipIds.includes(clip.id))
              .map((clip) => clip.id),
            arrangement.midiClips
              .filter((clip) => selectedClipIds.includes(clip.id))
              .map((clip) => clip.id),
          ),
        ).then(() => setSelectedClipIds([]));
      } else {
        return false;
      }
      return true;
    },
    [
      activeSession,
      commit,
      displayTickRef,
      pasteTimelineClips,
      removeTimelineClips,
      readSelectedClipIds,
      setSelectedClipIds,
      snapTick,
      splitClip,
      splitMidiClip,
    ],
  );

  return {
    snapGuideRef,
    marqueeRef,
    commit,
    snapTick,
    selectClip,
    beginMarquee,
    handleKeyboard,
    ...clipInteractions,
  };
}
