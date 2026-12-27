import { useCallback, useEffect, useMemo, useRef, useState, type CSSProperties } from 'react';
import { visualThemeEntry, type ColorMode, type VisualSnapshot } from '@riffra/visual-renderer';
import { secondsToTicks } from '@/model/timebase';
import {
  selectStoppedPlayheadTick,
  useActiveSession,
  useMirror,
  useSessionActions,
  useView,
  type ShowcaseFrame,
} from '@/session';
import styles from './ShowcaseWorkspace.module.css';

/** CSS size of the video frames; the theme is laid out at this size and scaled to fit. */
const FRAME_SIZES = {
  '16:9': { width: 1920, height: 1080 },
  '9:16': { width: 1080, height: 1920 },
} as const;

interface Size {
  width: number;
  height: number;
}

interface ShowcaseStageProps {
  snapshot: VisualSnapshot;
  colorMode: ColorMode;
  onColorModeChange: (mode: ColorMode) => void;
  frame: ShowcaseFrame;
  /** Whether the theme itself offers the color mode choice. */
  allowColorModeChange: boolean;
}

/**
 * Places the frame in the viewport: the whole work area for `free`, otherwise the
 * fixed video size scaled to the largest fit and centered.
 */
function frameStyle(frame: ShowcaseFrame, viewport: Size | null): CSSProperties | undefined {
  if (frame === 'free') return undefined;
  const size = FRAME_SIZES[frame];
  if (!viewport) return { ...size, visibility: 'hidden' };
  const scale = Math.min(viewport.width / size.width, viewport.height / size.height);
  const x = (viewport.width - size.width * scale) / 2;
  const y = (viewport.height - size.height * scale) / 2;
  return { ...size, transform: `translate(${x}px, ${y}px) scale(${scale})` };
}

/** Mounts the theme and keeps it on the playback position. */
export function ShowcaseStage({
  snapshot,
  colorMode,
  onColorModeChange,
  frame,
  allowColorModeChange,
}: ShowcaseStageProps) {
  const showcaseThemeId = useView((view) => view.workspace.showcaseThemeId);
  const themeEntry = visualThemeEntry(showcaseThemeId);
  const theme = useMemo(() => themeEntry.create(), [themeEntry]);
  const viewportRef = useRef<HTMLDivElement>(null);
  const containerRef = useRef<HTMLDivElement>(null);
  const [viewport, setViewport] = useState<Size | null>(null);
  const snapshotRef = useRef(snapshot);
  snapshotRef.current = snapshot;
  const drawRef = useRef<() => void>(() => undefined);
  const playing = useMirror((mirror) => mirror.transportStatus?.state === 'playing');
  const displayTick = useMirror(selectStoppedPlayheadTick);
  const { currentSeconds, seek } = useSessionActions().transport;
  const timebase = useActiveSession((active) => active.session.arrangement.timebase);

  useEffect(() => {
    const container = containerRef.current;
    if (!container) return;
    let active = true;
    void theme.mount(container, snapshotRef.current).then(() => {
      if (!active) return;
      drawRef.current();
    });
    return () => {
      active = false;
      theme.unmount();
    };
  }, [theme]);

  useEffect(() => {
    const element = viewportRef.current;
    if (!element) return;
    const observer = new ResizeObserver(([entry]) => {
      if (entry) setViewport({ width: entry.contentRect.width, height: entry.contentRect.height });
    });
    observer.observe(element);
    return () => observer.disconnect();
  }, []);

  useEffect(() => {
    theme.updateSnapshot?.(snapshot);
  }, [theme, snapshot]);

  const seekToTime = useCallback(
    (timeSec: number) => void seek(secondsToTicks(timeSec, timebase)),
    [seek, timebase],
  );

  const draw = useCallback(() => {
    theme.render(snapshot, currentSeconds(timebase), {
      colorMode,
      layout: frame,
      onSeek: seekToTime,
      onColorModeChange: allowColorModeChange ? onColorModeChange : undefined,
    });
  }, [
    theme,
    snapshot,
    colorMode,
    frame,
    allowColorModeChange,
    currentSeconds,
    seekToTime,
    timebase,
    onColorModeChange,
  ]);
  drawRef.current = draw;

  useEffect(() => {
    if (!playing) return;
    draw();
    let frameId = requestAnimationFrame(function loop() {
      draw();
      frameId = requestAnimationFrame(loop);
    });
    return () => cancelAnimationFrame(frameId);
  }, [playing, draw]);

  useEffect(() => {
    if (playing) return;
    draw();
  }, [playing, displayTick, draw]);

  return (
    <div ref={viewportRef} className={styles.viewport}>
      <div ref={containerRef} className={styles.frame} style={frameStyle(frame, viewport)} />
    </div>
  );
}
