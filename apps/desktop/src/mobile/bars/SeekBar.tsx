import { useCallback, useEffect, useRef } from 'react';
import { sessionEndTick } from '@/model/clip-time';
import {
  selectStoppedPlayheadTick,
  useActiveSession,
  useMirror,
  usePlaybackFrame,
  useSessionActions,
} from '@/session';
import { formatMinutes } from '../model/clock';
import { Slider } from '../ui/Slider';
import styles from './TransportBar.module.css';

/** Elapsed time, the draggable position and the song's length. */
export function SeekBar({ disabled }: { disabled: boolean }) {
  const session = useActiveSession((active) => active.session);
  const { timebase } = session.arrangement;
  const endTick = Math.max(1, sessionEndTick(session));
  const { playhead, seek } = useSessionActions().transport;
  const stoppedTick = useMirror(selectStoppedPlayheadTick);
  const sliderRef = useRef<HTMLDivElement>(null);
  const elapsedRef = useRef<HTMLSpanElement>(null);
  const dragging = useRef(false);

  const show = useCallback(
    (tick: number) => {
      const slider = sliderRef.current;
      const elapsed = elapsedRef.current;
      if (!slider || !elapsed) return;
      slider.style.setProperty('--position', String(Math.min(1, Math.max(0, tick / endTick))));
      const text = formatMinutes(tick, timebase);
      if (elapsed.textContent === text) return;
      elapsed.textContent = text;
      slider.setAttribute('aria-valuenow', String(Math.round((tick / endTick) * 100)));
      slider.setAttribute('aria-valuetext', text);
    },
    [endTick, timebase],
  );
  const showPlayhead = useCallback(() => {
    if (!dragging.current) show(playhead.current);
  }, [playhead, show]);

  useEffect(showPlayhead, [showPlayhead, stoppedTick]);
  usePlaybackFrame(() => showPlayhead);

  return (
    <>
      <span ref={elapsedRef} className={styles.time} />
      <Slider
        ref={sliderRef}
        aria-label="Playback position"
        touch="jump"
        step={0.01}
        disabled={disabled}
        getPosition={() => Math.min(1, playhead.current / endTick)}
        onBegin={() => {
          dragging.current = true;
        }}
        onSlide={(position) => show(position * endTick)}
        onEnd={(position) => {
          dragging.current = false;
          void seek(position * endTick);
        }}
        onCancel={() => {
          dragging.current = false;
          showPlayhead();
        }}
      />
      <span className={styles.time}>{formatMinutes(endTick, timebase)}</span>
    </>
  );
}
