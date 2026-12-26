import { useCallback, useEffect, useRef } from 'react';
import {
  selectStoppedPlayheadTick,
  useMirror,
  usePlaybackFrame,
  useSessionActions,
} from '@/session';
import { TRACK_HEADER_WIDTH } from '@/features/timeline/model/timeline-layout';
import styles from './TimelineView.module.css';

export function TimelinePlayhead({ pixelsPerTick }: { pixelsPerTick: number }) {
  const positionRef = useSessionActions().transport.playhead;
  const positionTick = useMirror(selectStoppedPlayheadTick);
  const elementRef = useRef<HTMLDivElement>(null);

  const updatePosition = useCallback(() => {
    const element = elementRef.current;
    if (element) {
      element.style.transform = `translate3d(${
        TRACK_HEADER_WIDTH + positionRef.current * pixelsPerTick
      }px, 0, 0)`;
    }
  }, [pixelsPerTick, positionRef]);

  useEffect(() => {
    updatePosition();
  }, [positionTick, updatePosition]);

  usePlaybackFrame(() => updatePosition);

  return (
    <div ref={elementRef} className={styles.playhead}>
      <span />
    </div>
  );
}
