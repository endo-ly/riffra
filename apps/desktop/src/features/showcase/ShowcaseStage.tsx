import { useCallback, useEffect, useRef, useState, type CSSProperties } from 'react';
import {
  createStudioConsoleTheme,
  type ColorMode,
  type VisualSnapshot,
} from '@riffra/visual-renderer';
import { secondsToTicks } from '@/model/timebase';
import {
  selectShowcaseClean,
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
}: {
  snapshot: VisualSnapshot;
  colorMode: ColorMode;
  onColorModeChange: (mode: ColorMode) => void;
}) {
  const [theme] = useState(createStudioConsoleTheme);
  const viewportRef = useRef<HTMLDivElement>(null);
  const containerRef = useRef<HTMLDivElement>(null);
  const [viewport, setViewport] = useState<Size | null>(null);
  const showcaseFrame = useView((view) => view.workspace.showcaseFrame);
  const clean = useView(selectShowcaseClean);
  const initialSnapshot = useRef(snapshot);
  const playing = useMirror((mirror) => mirror.transportStatus?.state === 'playing');
  const displayTick = useMirror(selectStoppedPlayheadTick);
  const { currentSeconds, seek } = useSessionActions().transport;
  const timebase = useActiveSession((active) => active.session.arrangement.timebase);

  useEffect(() => {
    const container = containerRef.current;
    if (!container) return;
    void theme.mount(container, initialSnapshot.current);
    return () => theme.unmount();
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
      layout: showcaseFrame,
      onSeek: seekToTime,
      // Video frames and clean display show the legend alone, so no select can hold focus there.
      onColorModeChange: showcaseFrame === 'free' && !clean ? onColorModeChange : undefined,
    });
  }, [
    theme,
    snapshot,
    colorMode,
    showcaseFrame,
    clean,
    currentSeconds,
    seekToTime,
    timebase,
    onColorModeChange,
  ]);

  useEffect(() => {
    if (!playing) return;
    draw();
    let frame = requestAnimationFrame(function loop() {
      draw();
      frame = requestAnimationFrame(loop);
    });
    return () => cancelAnimationFrame(frame);
  }, [playing, draw]);

  useEffect(() => {
    if (playing) return;
    draw();
  }, [playing, displayTick, draw]);

  return (
    <div ref={viewportRef} className={styles.viewport}>
      <div
        ref={containerRef}
        className={styles.frame}
        style={frameStyle(showcaseFrame, viewport)}
      />
    </div>
  );
}
