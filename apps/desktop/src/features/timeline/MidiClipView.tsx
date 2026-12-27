import { memo } from 'react';
import type { ClipId, MidiClip } from '@/model/generated';
import { ClipNotes } from './content/ClipNotes';
import styles from './TimelineClip.module.css';

interface MidiClipViewProps {
  clip: MidiClip;
  pixelsPerTick: number;
  lane: number;
  laneHeight: number;
  selected: boolean;
  onSelect: (clipId: ClipId, append?: boolean) => void;
  onMove: (event: React.PointerEvent<HTMLButtonElement>, clip: MidiClip) => void;
  onTrim: (
    event: React.PointerEvent<HTMLSpanElement>,
    clip: MidiClip,
    side: 'left' | 'right',
  ) => void;
  onOpenEditor?: (clip: MidiClip) => void;
  onContextMenu?: (event: React.MouseEvent, clip: MidiClip) => void;
}

export const MidiClipView = memo(function MidiClipView(props: MidiClipViewProps) {
  const { clip } = props;
  const widthTicks = Math.max(1, clip.durationTicks);
  return (
    <button
      data-clip-id={clip.id}
      data-clip-kind="midi"
      aria-pressed={props.selected}
      className={`${styles.clip} ${styles.midiClip} ${props.selected ? styles.selected : ''}`}
      style={{
        left: clip.startTick * props.pixelsPerTick,
        width: Math.max(24, widthTicks * props.pixelsPerTick),
        top: props.lane * props.laneHeight + 6,
        height: props.laneHeight - 12,
        opacity: clip.muted ? 0.48 : 1,
      }}
      onClick={(event) => {
        if (event.ctrlKey || event.shiftKey) {
          props.onSelect(clip.id, true);
        } else if (!props.selected) {
          props.onSelect(clip.id);
        }
      }}
      onPointerDown={(event) => props.onMove(event, clip)}
      onContextMenu={(event) => {
        if ((event.target as HTMLElement).closest('[data-clip-handle]')) return;
        props.onContextMenu?.(event, clip);
      }}
      onDoubleClick={() => props.onOpenEditor?.(clip)}
    >
      <header className={styles.clipHeader}>
        <strong>{clip.name}</strong>
        {clip.muted && <span>MUTED</span>}
      </header>
      <ClipNotes notes={clip.notes} durationTicks={clip.durationTicks} />
      <span
        data-clip-handle
        className={`${styles.trimHandle} ${styles.trimLeft}`}
        onPointerDown={(event) => props.onTrim(event, clip, 'left')}
      />
      <span
        data-clip-handle
        className={`${styles.trimHandle} ${styles.trimRight}`}
        onPointerDown={(event) => props.onTrim(event, clip, 'right')}
      />
    </button>
  );
});
