import { memo, useState } from 'react';
import type { TrackId, TrackKind } from '@/model/generated';
import { AudioClipView } from './AudioClipView';
import { MidiClipView } from './MidiClipView';
import { trackLaneHeight, type TrackTimeline } from '@/features/timeline/model/timeline-layout';
import { isBrowserItemDrag } from '@/shared/browser-drag';
import type { TimelineTrackProps } from './TimelineTrack';
import styles from './TrackLane.module.css';

interface TrackLaneProps extends Pick<
  TimelineTrackProps,
  | 'timebase'
  | 'analyses'
  | 'selectedClipIds'
  | 'unavailableClipIds'
  | 'selected'
  | 'timelineWidth'
  | 'pixelsPerTick'
  | 'trackSize'
  | 'changeHighlightRange'
  | 'onDrop'
  | 'onContextMenu'
  | 'onDoubleClickLane'
  | 'onSelect'
  | 'onMove'
  | 'onTrim'
  | 'onFade'
  | 'onAudioClipContextMenu'
  | 'onMoveMidi'
  | 'onTrimMidi'
  | 'onOpenMidiEditor'
  | 'onMidiClipContextMenu'
> {
  trackId: TrackId;
  trackKind: TrackKind;
  timeline: TrackTimeline;
  inaudible: boolean;
}

export const TrackLane = memo(function TrackLane(props: TrackLaneProps) {
  const [dragOver, setDragOver] = useState(false);
  const laneHeight = trackLaneHeight(props.trackSize);
  return (
    <div
      className={`${styles.lane} ${dragOver ? styles.laneDragOver : ''}`}
      data-selected={props.selected || undefined}
      data-inaudible={props.inaudible || undefined}
      data-midi-empty-lane={props.trackKind === 'instrument' ? true : undefined}
      style={{ width: props.timelineWidth }}
      onDragOver={(event) => {
        if (!isBrowserItemDrag(event)) return;
        event.preventDefault();
        event.dataTransfer.dropEffect = 'copy';
      }}
      onDragEnter={() => setDragOver(true)}
      onDragLeave={(event) => {
        if (!event.currentTarget.contains(event.relatedTarget as Node)) setDragOver(false);
      }}
      onDrop={(event) => {
        event.stopPropagation();
        setDragOver(false);
        props.onDrop(event, props.trackId, props.trackKind);
      }}
      onContextMenu={(event) => {
        if ((event.target as HTMLElement).closest('[data-clip-id]')) return;
        const bounds = event.currentTarget.getBoundingClientRect();
        const tick = Math.max(0, (event.clientX - bounds.left) / props.pixelsPerTick);
        props.onContextMenu?.(event, props.trackId, tick);
      }}
      onDoubleClick={(event) => {
        if ((event.target as HTMLElement).closest('[data-clip-id]')) return;
        const bounds = event.currentTarget.getBoundingClientRect();
        const tick = Math.max(0, (event.clientX - bounds.left) / props.pixelsPerTick);
        props.onDoubleClickLane?.(event, props.trackId, tick);
      }}
    >
      {props.timeline.audioItems.map(({ clip, key }) => (
        <AudioClipView
          key={key}
          clip={clip}
          analysis={props.analyses[clip.assetId]}
          timebase={props.timebase}
          pixelsPerTick={props.pixelsPerTick}
          lane={props.timeline.lanes.get(key) ?? 0}
          laneHeight={laneHeight}
          selected={props.selectedClipIds.has(clip.id)}
          missing={props.unavailableClipIds.has(clip.id)}
          onSelect={props.onSelect}
          onMove={props.onMove}
          onTrim={props.onTrim}
          onFade={props.onFade}
          onContextMenu={props.onAudioClipContextMenu}
        />
      ))}
      {props.timeline.midiItems.map(({ clip, key }) => (
        <MidiClipView
          key={key}
          clip={clip}
          pixelsPerTick={props.pixelsPerTick}
          lane={props.timeline.lanes.get(key) ?? 0}
          laneHeight={laneHeight}
          selected={props.selectedClipIds.has(clip.id)}
          onSelect={props.onSelect}
          onMove={props.onMoveMidi}
          onTrim={props.onTrimMidi}
          onOpenEditor={props.onOpenMidiEditor}
          onContextMenu={props.onMidiClipContextMenu}
        />
      ))}
      {props.changeHighlightRange && (
        <div
          className={styles.changeHighlight}
          data-change-highlight="lane"
          aria-hidden="true"
          style={{
            left: props.changeHighlightRange.startTick * props.pixelsPerTick,
            width: Math.max(
              2,
              (props.changeHighlightRange.endTick - props.changeHighlightRange.startTick) *
                props.pixelsPerTick,
            ),
          }}
        />
      )}
    </div>
  );
});
