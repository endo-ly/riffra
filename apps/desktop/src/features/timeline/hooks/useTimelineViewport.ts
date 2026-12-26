import { useCallback, useEffect, useRef, useState, type MutableRefObject } from 'react';
import type { ProjectTimebase } from '@/model/generated';
import {
  TRACK_HEADER_WIDTH,
  BASE_PIXELS_PER_QUARTER,
} from '@/features/timeline/model/timeline-layout';
import { useMirror, usePlaybackFrame, useSessionSnapshot } from '@/session';
import { scrollWheelVertically } from '@/shared/input';
import {
  applyProgrammaticScroll,
  FOLLOW_LINE_RATIO,
  readFollowScroll,
  writeFollowScroll,
} from '@/shared/dom/scroll';

interface UseTimelineViewportOptions {
  timebase: ProjectTimebase;
  displayTickRef: MutableRefObject<number>;
}

// 10% fits a few minutes of song on one screen; 1600% gives a quarter note 384 px.
const MIN_ZOOM = 0.1;
const MAX_ZOOM = 16;
const WHEEL_PIXELS_PER_NOTCH = 40;

export function useTimelineViewport({ timebase, displayTickRef }: UseTimelineViewportOptions) {
  const snapshot = useSessionSnapshot();
  const discontinuity = useMirror((mirror) => mirror.transportStatus?.discontinuity ?? null);
  const [zoom, setZoom] = useState(1);
  const rulerRef = useRef<HTMLDivElement>(null);
  const scrollerRef = useRef<HTMLDivElement>(null);
  const programmaticScrollRef = useRef(false);
  const followPausedRef = useRef(false);
  const previousDiscontinuityRef = useRef<number | null>(null);
  const pixelsPerTick = (BASE_PIXELS_PER_QUARTER * zoom) / timebase.ppq;

  const applyZoom = (next: number, clientX?: number) => {
    const bounded = Math.min(MAX_ZOOM, Math.max(MIN_ZOOM, next));
    const scroller = scrollerRef.current;
    if (!scroller) return setZoom(bounded);
    const bounds = scroller.getBoundingClientRect();
    const cursor = (clientX ?? bounds.left + bounds.width / 2) - bounds.left;
    const tick = Math.max(0, (scroller.scrollLeft + cursor - TRACK_HEADER_WIDTH) / pixelsPerTick);
    setZoom(bounded);
    requestAnimationFrame(() => {
      const nextPixels = (BASE_PIXELS_PER_QUARTER * bounded) / timebase.ppq;
      applyProgrammaticScroll(
        scroller,
        'scrollLeft',
        TRACK_HEADER_WIDTH + tick * nextPixels - cursor,
        programmaticScrollRef,
      );
    });
  };

  const zoomToRange = useCallback(
    (startTick: number, endTick: number) => {
      const scroller = scrollerRef.current;
      if (!scroller) return;
      const span = Math.max(1, endTick - startTick);
      const usableWidth = Math.max(1, scroller.clientWidth - TRACK_HEADER_WIDTH - 32);
      const bounded = Math.min(
        MAX_ZOOM,
        Math.max(MIN_ZOOM, (usableWidth / span / BASE_PIXELS_PER_QUARTER) * timebase.ppq),
      );
      setZoom(bounded);
      requestAnimationFrame(() => {
        const nextPixels = (BASE_PIXELS_PER_QUARTER * bounded) / timebase.ppq;
        applyProgrammaticScroll(
          scroller,
          'scrollLeft',
          TRACK_HEADER_WIDTH + startTick * nextPixels - 16,
          programmaticScrollRef,
        );
      });
    },
    [timebase.ppq],
  );

  // Track vertical scroll so the ruler and ruler corner stay sticky to the top
  // of the scrolling viewport without leaving the timeline's horizontal flow.
  useEffect(() => {
    const scroller = scrollerRef.current;
    if (!scroller) return;
    const onScroll = () => {
      if (rulerRef.current)
        rulerRef.current.style.transform = `translate3d(0, ${scroller.scrollTop}px, 0)`;
    };
    scroller.addEventListener('scroll', onScroll, { passive: true });
    onScroll();
    return () => {
      scroller.removeEventListener('scroll', onScroll);
    };
  }, []);

  // A plain vertical wheel scrolls the tracks a fixed small distance per notch.
  // The listener is not passive so it can replace the WebView's scroll.
  useEffect(() => {
    const scroller = scrollerRef.current;
    if (!scroller) return;
    const onWheel = (event: WheelEvent) =>
      scrollWheelVertically(scroller, event, WHEEL_PIXELS_PER_NOTCH);
    scroller.addEventListener('wheel', onWheel, { passive: false });
    return () => scroller.removeEventListener('wheel', onWheel);
  }, []);

  // Follow the playhead during playback: once the playhead crosses the follow
  // line the view scrolls continuously to keep it there. A manual scroll pauses
  // the follow while the playhead stays in view; when it leaves the viewport the
  // follow resumes automatically.
  usePlaybackFrame(() => {
    const scroller = scrollerRef.current;
    if (!scroller) return;
    const playheadX = TRACK_HEADER_WIDTH + displayTickRef.current * pixelsPerTick;
    const target = readFollowScroll(scroller, playheadX, followPausedRef);
    if (target === null) return;
    return () => writeFollowScroll(scroller, target, programmaticScrollRef);
  });

  useEffect(() => {
    const scroller = scrollerRef.current;
    if (!scroller) return;
    const onScroll = () => {
      if (programmaticScrollRef.current) {
        programmaticScrollRef.current = false;
        return;
      }
      followPausedRef.current = true;
    };
    scroller.addEventListener('scroll', onScroll, { passive: true });
    return () => scroller.removeEventListener('scroll', onScroll);
  }, []);

  useEffect(() => {
    if (discontinuity === null) return;
    const previous = previousDiscontinuityRef.current;
    previousDiscontinuityRef.current = discontinuity;
    if (previous === null || previous === discontinuity) return;

    const scroller = scrollerRef.current;
    const transport = snapshot().mirror.transportStatus;
    if (!scroller || !transport) return;
    const playheadX = TRACK_HEADER_WIDTH + transport.timelineTick * pixelsPerTick;
    applyProgrammaticScroll(
      scroller,
      'scrollLeft',
      playheadX - scroller.clientWidth * FOLLOW_LINE_RATIO,
      programmaticScrollRef,
    );
    followPausedRef.current = false;
  }, [discontinuity, pixelsPerTick, snapshot]);

  return { scrollerRef, rulerRef, zoom, pixelsPerTick, applyZoom, zoomToRange };
}
