import { useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react';
import { barLabelInterval } from '@/model/clip-grid';
import type { ProjectTimebase } from '@/model/generated';
import { ticksPerBar } from '@/model/timebase';
import {
  selectStoppedPlayheadTick,
  useMirror,
  usePlaybackFrame,
  useSessionActions,
} from '@/session';
import {
  fitTimeWidth,
  followPlayhead,
  pinchView,
  SONG_END_PADDING,
  TRACK_COLUMN_WIDTH,
  type PinchPoint,
  type TimelineView,
} from '../model/timeline-view';
import { usePanAndPinch } from './usePanAndPinch';

/**
 * The scroll and time width of Edit. Both change on every frame of a gesture, so
 * they live in the DOM: clips are placed from the `--tick` width of the content,
 * and React renders only when the ruler needs other bar numbers.
 */
export function useEditViewport(timebase: ProjectTimebase, songTicks: number) {
  const scrollerRef = useRef<HTMLDivElement>(null);
  const contentRef = useRef<HTMLDivElement>(null);
  const playheadRef = useRef<HTMLDivElement>(null);
  const pixelsPerQuarter = useRef(0);
  const narrowest = useRef(0);
  /** Whether the user chose the time width, which a new screen size then keeps. */
  const zoomed = useRef(false);
  const touching = useRef(false);
  const released = useRef(false);
  /** Unrounded scroll of the gesture; the browser keeps whole device pixels only. */
  const position = useRef({ x: 0, y: 0 });
  const pinch = useRef<{ view: TimelineView; from: PinchPoint } | null>(null);
  const [labelEveryBars, setLabelEveryBars] = useState(1);
  const { playhead } = useSessionActions().transport;
  const stoppedTick = useMirror(selectStoppedPlayheadTick);
  const { ppq } = timebase;
  const barQuarters = ticksPerBar(timebase) / ppq;

  const placePlayhead = useCallback(() => {
    if (playheadRef.current)
      playheadRef.current.style.transform = `translate3d(${(playhead.current / ppq) * pixelsPerQuarter.current}px, 0, 0)`;
  }, [playhead, ppq]);

  const applyView = useCallback(
    (view: TimelineView) => {
      const scroller = scrollerRef.current;
      const content = contentRef.current;
      if (!scroller || !content) return;
      pixelsPerQuarter.current = view.pixelsPerQuarter;
      content.style.setProperty('--tick', `${view.pixelsPerQuarter / ppq}px`);
      scroller.scrollLeft = view.scrollLeft;
      placePlayhead();
      setLabelEveryBars(barLabelInterval(view.pixelsPerQuarter * barQuarters));
    },
    [barQuarters, placePlayhead, ppq],
  );

  useLayoutEffect(() => {
    const scroller = scrollerRef.current;
    if (!scroller) return;
    const fit = () => {
      const fitted = fitTimeWidth(scroller.clientWidth - TRACK_COLUMN_WIDTH, songTicks / ppq);
      narrowest.current = fitted.narrowest;
      applyView({
        scrollLeft: scroller.scrollLeft,
        pixelsPerQuarter: zoomed.current
          ? Math.max(fitted.narrowest, pixelsPerQuarter.current)
          : fitted.opening,
      });
    };
    fit();
    const observer = new ResizeObserver(fit);
    observer.observe(scroller);
    return () => observer.disconnect();
  }, [applyView, ppq, songTicks]);

  usePanAndPinch(scrollerRef, {
    onStart: () => {
      const scroller = scrollerRef.current;
      if (!scroller) return;
      touching.current = true;
      position.current = { x: scroller.scrollLeft, y: scroller.scrollTop };
    },
    onPan: (deltaX, deltaY) => {
      const scroller = scrollerRef.current;
      if (!scroller) return;
      const maxX = scroller.scrollWidth - scroller.clientWidth;
      const maxY = scroller.scrollHeight - scroller.clientHeight;
      const { x, y } = position.current;
      position.current = {
        x: Math.min(maxX, Math.max(0, x - deltaX)),
        y: Math.min(maxY, Math.max(0, y - deltaY)),
      };
      scroller.scrollLeft = position.current.x;
      scroller.scrollTop = position.current.y;
    },
    onPinchStart: (point) => {
      const scroller = scrollerRef.current;
      if (!scroller) return;
      zoomed.current = true;
      pinch.current = {
        view: { scrollLeft: scroller.scrollLeft, pixelsPerQuarter: pixelsPerQuarter.current },
        from: inLanes(point),
      };
    },
    onPinch: (point) => {
      if (!pinch.current) return;
      const view = pinchView(
        pinch.current.view,
        pinch.current.from,
        inLanes(point),
        narrowest.current,
      );
      applyView(view);
      position.current.x = view.scrollLeft;
    },
    onRest: () => {
      touching.current = false;
      released.current = true;
    },
  });

  useEffect(() => {
    placePlayhead();
    // The next playback follows from its start, wherever the view was left.
    if (stoppedTick !== null) released.current = false;
  }, [placePlayhead, stoppedTick]);

  usePlaybackFrame(() => {
    const scroller = scrollerRef.current;
    if (!scroller) return;
    if (touching.current) return placePlayhead;
    const laneWidth = scroller.clientWidth - TRACK_COLUMN_WIDTH;
    const follow = followPlayhead({
      playheadX: (playhead.current / ppq) * pixelsPerQuarter.current,
      scrollLeft: scroller.scrollLeft,
      laneWidth,
      maxScrollLeft: Math.max(
        0,
        (songTicks / ppq) * pixelsPerQuarter.current + SONG_END_PADDING - laneWidth,
      ),
      released: released.current,
    });
    released.current = follow.released;
    return () => {
      placePlayhead();
      if (follow.scrollLeft !== null) scroller.scrollLeft = follow.scrollLeft;
    };
  });

  return { scrollerRef, contentRef, playheadRef, labelEveryBars };
}

function inLanes({ centerX, distance }: PinchPoint): PinchPoint {
  return { centerX: centerX - TRACK_COLUMN_WIDTH, distance };
}
