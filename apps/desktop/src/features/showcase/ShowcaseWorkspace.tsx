import { useCallback, useEffect, useRef, useState, type CSSProperties } from 'react';
import {
  createStudioConsoleTheme,
  type ColorMode,
  type VisualSnapshot,
} from '@riffra/visual-renderer';
import { secondsToTicks } from '@/model/timebase';
import { selectShowcaseClean, selectStoppedPlayheadTick } from '@/session/selectors';
import { useSession } from '@/session/session-context';
import type { ShowcaseFrame } from '@/session/slices/workspace';
import { CleanDisplayExit } from './CleanDisplayExit';
import { useVisualSnapshot } from './hooks/useVisualSnapshot';
import styles from './ShowcaseWorkspace.module.css';

/** Fills the work area with the visualizer for the active Project. */
export function ShowcaseWorkspace() {
  const { snapshot, loading } = useVisualSnapshot();
  const colorMode = useSession((state) => state.workspace.showcaseColorMode);
  const setColorMode = useSession((state) => state.workspace.setShowcaseColorMode);
  const clean = useSession(selectShowcaseClean);

  return (
    <section className={styles.showcase} aria-label="Showcase" data-showcase-workspace>
      {snapshot ? (
        <ShowcaseStage snapshot={snapshot} colorMode={colorMode} onColorModeChange={setColorMode} />
      ) : loading ? (
        <div className={styles.status} role="status" aria-live="polite">
          <span>Preparing Showcase…</span>
        </div>
      ) : (
        <div className={styles.empty}>
          <h2>Nothing to visualize yet</h2>
          <p>Add a clip to the arrangement, then return here to watch the music play.</p>
        </div>
      )}
      {clean && <CleanDisplayExit />}
    </section>
  );
}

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
function ShowcaseStage({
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
  const showcaseFrame = useSession((state) => state.workspace.showcaseFrame);
  const clean = useSession(selectShowcaseClean);
  const initialSnapshot = useRef(snapshot);
  const playing = useSession((state) => state.transport.status?.state === 'playing');
  const displayTick = useSession(selectStoppedPlayheadTick);
  const currentSeconds = useSession((state) => state.transport.currentSeconds);
  const seek = useSession((state) => state.transport.seek);
  const timebase = useSession(
    (state) => state.project.boot?.canonical.session.arrangement.timebase ?? null,
  );

  useEffect(() => {
    const container = containerRef.current;
    if (!container) return;
    void theme.mount(container, initialSnapshot.current);
    return () => theme.unmount();
  }, [theme]);

  useEffect(() => {
    const element = viewportRef.current;
    if (!element) return;
    const observer = new ResizeObserver(([entry]) =>
      setViewport({ width: entry.contentRect.width, height: entry.contentRect.height }),
    );
    observer.observe(element);
    return () => observer.disconnect();
  }, []);

  useEffect(() => {
    theme.updateSnapshot?.(snapshot);
  }, [theme, snapshot]);

  const draw = useCallback(() => {
    if (!timebase) return;
    theme.render(snapshot, currentSeconds(timebase), {
      colorMode,
      layout: showcaseFrame,
      onSeek: (timeSec) => void seek(secondsToTicks(timeSec, timebase)),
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
    seek,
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
