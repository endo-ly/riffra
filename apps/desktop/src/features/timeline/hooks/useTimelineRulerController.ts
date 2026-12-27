import type { EditorCommit } from './useTimelineEditor';
import { useCallback, useEffect, useState, type MutableRefObject, type PointerEvent } from 'react';
import type { CreativeSession, Marker, WorkState } from '@/model/generated';
import { useAtComputer, useSessionActions, useSessionApi } from '@/session';
import { tickToMusicalPosition } from '@/model/time-format';
import { isEditableTypingTarget } from '@/shared/input';
import { usePointerGesture } from '@/shared/hooks/usePointerGesture';

type RangeKind = 'loop' | 'punch';

interface TimeSelection {
  startTick: number;
  endTick: number;
}

interface LoopPreview {
  enabled: boolean;
  startTick: number;
  endTick: number;
}

interface PunchPreview {
  startTick: number;
  endTick: number;
}

interface TimelineRulerControllerOptions {
  arrangement: CreativeSession['arrangement'];
  work: WorkState;
  commit: EditorCommit;
  snapTick: (raw: number, temporaryOff?: boolean) => number;
  pixelsPerTick: number;
  displayTickRef: MutableRefObject<number>;
  selectedClipCount: number;
}

export function useTimelineRulerController({
  arrangement,
  work,
  commit,
  snapTick,
  pixelsPerTick,
  displayTickRef,
  selectedClipCount,
}: TimelineRulerControllerOptions) {
  const api = useSessionApi();
  const atComputer = useAtComputer();
  const { seek } = useSessionActions().transport;
  const startGesture = usePointerGesture();
  const [selectedMarkerId, setSelectedMarkerId] = useState<string | null>(null);
  const [selectedRange, setSelectedRange] = useState<RangeKind | null>(null);
  const [markerRename, setMarkerRename] = useState<{ markerId: string; name: string } | null>(null);
  const [timeSelection, setTimeSelection] = useState<TimeSelection | null>(null);
  const [loopPreview, setLoopPreview] = useState<LoopPreview | null>(null);
  const [punchPreview, setPunchPreview] = useState<PunchPreview | null>(null);

  const clearRulerSelection = useCallback(() => {
    setTimeSelection(null);
    setSelectedMarkerId(null);
    setSelectedRange(null);
  }, []);

  const selectRange = useCallback((range: RangeKind) => {
    setSelectedRange(range);
    setSelectedMarkerId(null);
  }, []);

  const position = useCallback(
    (tick: number) => tickToMusicalPosition(tick, arrangement.timebase),
    [arrangement.timebase],
  );

  const clearSelectedRange = useCallback(() => setSelectedRange(null), []);
  const clearTimeSelection = useCallback(() => setTimeSelection(null), []);
  const clearMarkerRename = useCallback(() => setMarkerRename(null), []);

  const selectMarker = useCallback((markerId: string | null) => {
    setSelectedMarkerId(markerId);
    setSelectedRange(null);
  }, []);

  const clearRange = useCallback(
    (range: RangeKind) => {
      const operation =
        range === 'loop'
          ? api.updateTimelineLoopRange(
              false,
              position(work.loopRange.startTick),
              position(work.loopRange.endTick),
            )
          : api.updateTimelinePunchRange(
              false,
              position(work.punchRange?.startTick ?? 0),
              position(work.punchRange?.endTick ?? 0),
            );
      void commit(operation);
    },
    [api, work.loopRange, work.punchRange, commit, position],
  );

  const addMarkerAt = useCallback(
    (tick: number) => {
      const existing = new Set(work.markers.map((marker) => marker.id));
      void commit(
        api.addMarker(position(snapTick(tick)), `Marker ${work.markers.length + 1}`),
      ).then((next) => {
        if (!next) return;
        const created = next.canonical.work.markers.find((marker) => !existing.has(marker.id));
        if (created) setSelectedMarkerId(created.id);
      });
    },
    [api, work.markers, commit, position, snapTick],
  );

  const moveMarker = useCallback(
    (marker: Marker, tick: number) => {
      void commit(api.updateMarker(marker.id, { position: position(snapTick(tick)) }));
    },
    [api, commit, position, snapTick],
  );

  const renameMarker = useCallback((marker: Marker) => {
    setMarkerRename({ markerId: marker.id, name: marker.name });
  }, []);

  const removeMarker = useCallback(
    (marker: Marker) => {
      void commit(api.removeMarker(marker.id)).then((next) => {
        if (next && selectedMarkerId === marker.id) setSelectedMarkerId(null);
      });
    },
    [api, commit, selectedMarkerId],
  );

  const updateMarkerRename = useCallback((name: string) => {
    setMarkerRename((current) => (current ? { ...current, name } : current));
  }, []);

  const saveMarkerRename = useCallback(() => {
    if (!markerRename) return;
    const marker = work.markers.find((item) => item.id === markerRename.markerId);
    const next = markerRename.name.trim();
    setMarkerRename(null);
    if (marker && next && next !== marker.name)
      void commit(api.updateMarker(marker.id, { name: next }));
  }, [api, work.markers, commit, markerRename]);

  const setLoopToSelection = useCallback(() => {
    if (!timeSelection) return;
    void commit(
      api.updateTimelineLoopRange(
        true,
        position(timeSelection.startTick),
        position(timeSelection.endTick),
      ),
    );
  }, [api, commit, position, timeSelection]);

  const setPunchToSelection = useCallback(() => {
    if (!timeSelection) return;
    void commit(
      api.updateTimelinePunchRange(
        true,
        position(timeSelection.startTick),
        position(timeSelection.endTick),
      ),
    );
  }, [api, commit, position, timeSelection]);

  const seekFromRuler = useCallback(
    (event: PointerEvent<HTMLDivElement>) => {
      if (
        (event.target as HTMLElement).closest(
          '[data-marker-id], [data-range-band], [data-range-handle]',
        )
      )
        return;
      setSelectedRange(null);
      const bounds = event.currentTarget.getBoundingClientRect();
      const originTick = snapTick((event.clientX - bounds.left) / pixelsPerTick, event.altKey);
      const originX = event.clientX;
      let seeking = true;
      void seek(originTick);
      const handle = (move: globalThis.PointerEvent) => {
        const tick = snapTick((move.clientX - bounds.left) / pixelsPerTick, move.altKey);
        if (seeking && Math.abs(move.clientX - originX) > 4) {
          seeking = false;
          setTimeSelection({
            startTick: Math.min(originTick, tick),
            endTick: Math.max(originTick, tick),
          });
          return;
        }
        if (seeking) {
          void seek(tick);
        } else {
          setTimeSelection((current) =>
            current
              ? { startTick: Math.min(originTick, tick), endTick: Math.max(originTick, tick) }
              : null,
          );
        }
      };
      startGesture(event, {
        onMove: handle,
        onEnd: () => {
          if (seeking) setTimeSelection(null);
        },
        onCancel: () => setTimeSelection(null),
      });
    },
    [seek, pixelsPerTick, snapTick, startGesture],
  );

  const dragRangeHandle = useCallback(
    (event: PointerEvent<HTMLSpanElement>, kind: RangeKind, boundary: 'start' | 'end') => {
      event.stopPropagation();
      event.preventDefault();
      const range = kind === 'loop' ? work.loopRange : work.punchRange;
      if (!range) return;
      const originX = event.clientX;
      const origin = boundary === 'start' ? range.startTick : range.endTick;
      const computeNext = (clientX: number, altKey: boolean) =>
        snapTick(origin + (clientX - originX) / pixelsPerTick, altKey);
      const clearPreview = () => {
        if (kind === 'loop') setLoopPreview(null);
        else setPunchPreview(null);
      };
      const applyPreview = (clientX: number, altKey: boolean) => {
        const next = computeNext(clientX, altKey);
        const startTick = boundary === 'start' ? next : range.startTick;
        const endTick = boundary === 'end' ? next : range.endTick;
        if (kind === 'loop')
          setLoopPreview({ enabled: work.loopRange.enabled, startTick, endTick });
        else setPunchPreview({ startTick, endTick });
      };
      const move = (pointer: globalThis.PointerEvent) =>
        applyPreview(pointer.clientX, pointer.altKey);
      const finish = (pointer: globalThis.PointerEvent) => {
        const next = computeNext(pointer.clientX, pointer.altKey);
        if (next === origin) {
          clearPreview();
          return;
        }
        const startTick = boundary === 'start' ? next : range.startTick;
        const endTick = boundary === 'end' ? next : range.endTick;
        const operation =
          kind === 'loop'
            ? api.updateTimelineLoopRange(
                work.loopRange.enabled,
                position(startTick),
                position(endTick),
              )
            : api.updateTimelinePunchRange(true, position(startTick), position(endTick));
        void commit(operation).finally(clearPreview);
      };
      startGesture(event, { onMove: move, onEnd: finish, onCancel: clearPreview });
      applyPreview(event.clientX, event.altKey);
    },
    [api, work.loopRange, work.punchRange, commit, pixelsPerTick, position, snapTick, startGesture],
  );

  const dragLoopHandle = useCallback(
    (event: PointerEvent<HTMLSpanElement>, boundary: 'start' | 'end') =>
      dragRangeHandle(event, 'loop', boundary),
    [dragRangeHandle],
  );

  const dragPunchHandle = useCallback(
    (event: PointerEvent<HTMLSpanElement>, boundary: 'start' | 'end') =>
      dragRangeHandle(event, 'punch', boundary),
    [dragRangeHandle],
  );

  const handleKeyboard = useCallback(
    (event: KeyboardEvent) => {
      if (event.defaultPrevented || isEditableTypingTarget(event.target)) return false;
      if (event.key === 'Escape') {
        clearRulerSelection();
        return true;
      }
      if (event.key === 'Delete' && selectedRange && selectedClipCount === 0) {
        const rangeIsActive =
          selectedRange === 'loop' ? work.loopRange.enabled : Boolean(work.punchRange);
        if (!rangeIsActive) {
          setSelectedRange(null);
          return true;
        }
        event.preventDefault();
        clearRange(selectedRange);
        setSelectedRange(null);
        return true;
      }
      if (event.key === 'Delete' && selectedMarkerId && selectedClipCount === 0) {
        const marker = work.markers.find((item) => item.id === selectedMarkerId);
        if (!marker) return false;
        event.preventDefault();
        removeMarker(marker);
        return true;
      }
      if (event.key.toLowerCase() === 'm' && !event.ctrlKey && !event.altKey && !event.metaKey) {
        event.preventDefault();
        addMarkerAt(displayTickRef.current);
        return true;
      }
      return false;
    },
    [
      addMarkerAt,
      work.loopRange.enabled,
      work.markers,
      work.punchRange,
      clearRange,
      clearRulerSelection,
      displayTickRef,
      removeMarker,
      selectedClipCount,
      selectedMarkerId,
      selectedRange,
    ],
  );

  useEffect(() => {
    if (!timeSelection) return;
    const onClick = (event: MouseEvent) => {
      const target = event.target as HTMLElement;
      if (target.closest('[data-time-selection-chip]')) return;
      if (target.closest('[data-arrange-ruler]')) return;
      if (target.closest('[data-midi-empty-lane]') && !target.closest('[data-clip-id]')) return;
      setTimeSelection(null);
    };
    document.addEventListener('click', onClick);
    return () => document.removeEventListener('click', onClick);
  }, [timeSelection]);

  return {
    selectedMarkerId,
    selectedRange,
    markerRename,
    timeSelection,
    loopPreview,
    clearRulerSelection,
    selectRange,
    clearSelectedRange,
    clearTimeSelection,
    selectMarker,
    clearRange,
    addMarkerAt,
    moveMarker,
    renameMarker,
    removeMarker,
    updateMarkerRename,
    saveMarkerRename,
    cancelMarkerRename: clearMarkerRename,
    setLoopToSelection,
    seekFromRuler,
    dragLoopHandle,
    /** The punch range and its edits, or `null` where nothing can be recorded. */
    punch: atComputer
      ? {
          range: punchPreview ?? work.punchRange,
          setToSelection: setPunchToSelection,
          dragHandle: dragPunchHandle,
        }
      : null,
    handleKeyboard,
  };
}
