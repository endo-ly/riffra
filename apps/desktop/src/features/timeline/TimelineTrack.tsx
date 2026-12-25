import type { EditorCommit } from '@/features/timeline/hooks/useTimelineEditor';
import { memo, useMemo, type CSSProperties } from 'react';
import type {
  AudioAnalysis,
  AudioClip,
  ClipId,
  MidiClip,
  ProjectTimebase,
  Track,
  TrackId,
} from '@/model/generated';
import type { TrackClips } from '@/model/session-read-model';
import {
  buildTrackTimeline,
  trackLaneHeight,
  type TrackSize,
} from '@/features/timeline/model/timeline-layout';
import { selectTrackWork, useMirror } from '@/session';
import { resolveTrackColor } from '@/model/track-color';
import { TrackHeader } from './TrackHeader';
import { TrackLane } from './TrackLane';
import styles from './TimelineView.module.css';

export interface TimelineTrackProps {
  sessionId: string;
  track: Track;
  trackIndex: number;
  clips: TrackClips;
  timebase: ProjectTimebase;
  analyses: Record<string, AudioAnalysis | null>;
  selectedClipIds: ReadonlySet<ClipId>;
  selected: boolean;
  focused: boolean;
  /** Whether any track in the session is soloed, which silences the others. */
  soloActive: boolean;
  unavailableClipIds: ReadonlySet<ClipId>;
  timelineWidth: number;
  pixelsPerTick: number;
  trackSize: TrackSize;
  changeHighlightRange?: { startTick: number; endTick: number };
  onCommit: EditorCommit;
  onDrop: (event: React.DragEvent, trackId: TrackId, trackKind: Track['kind']) => void;
  onContextMenu?: (event: React.MouseEvent, trackId: TrackId, tick: number) => void;
  onMove: (event: React.PointerEvent<HTMLButtonElement>, clip: AudioClip) => void;
  onMoveMidi: (event: React.PointerEvent<HTMLButtonElement>, clip: MidiClip) => void;
  onTrimMidi: (
    event: React.PointerEvent<HTMLSpanElement>,
    clip: MidiClip,
    side: 'left' | 'right',
  ) => void;
  onSelect: (clipId: ClipId, append?: boolean) => void;
  onSelectTrack: (trackId: TrackId) => void;
  onTrim: (
    event: React.PointerEvent<HTMLSpanElement>,
    clip: AudioClip,
    side: 'left' | 'right',
    sourceFrames: number,
  ) => void;
  onFade: (event: React.PointerEvent<HTMLSpanElement>, clip: AudioClip, side: 'in' | 'out') => void;
  onOpenMidiEditor?: (clip: MidiClip) => void;
  onDoubleClickLane?: (event: React.MouseEvent, trackId: TrackId, tick: number) => void;
  onAudioClipContextMenu?: (event: React.MouseEvent, clip: AudioClip) => void;
  onMidiClipContextMenu?: (event: React.MouseEvent, clip: MidiClip) => void;
  onRename: (trackId: TrackId, name: string) => void;
  onDuplicate: (trackId: TrackId) => void;
  onDelete: (trackId: TrackId) => void;
  onReorder: (sourceTrackId: TrackId, targetIndex: number, insertAfter: boolean) => void;
  onSetTrackSize: (trackId: TrackId, size: TrackSize) => void;
  onOpenDevices: (trackId: TrackId) => void;
}

export const TimelineTrack = memo(function TimelineTrack(props: TimelineTrackProps) {
  const { track, clips, timebase, trackSize } = props;
  const trackWork = useMirror((mirror) => selectTrackWork(mirror, track.id));
  const timeline = useMemo(() => buildTrackTimeline(clips, timebase), [clips, timebase]);
  const inaudible = trackWork.muted || (props.soloActive && !trackWork.solo);
  return (
    <div
      className={styles.trackRow}
      style={
        {
          '--track-height': `${timeline.laneCount * trackLaneHeight(trackSize)}px`,
          '--track-color': resolveTrackColor(trackWork.color, props.trackIndex),
        } as CSSProperties
      }
      data-arrange-track
      data-track-id={track.id}
      data-selected={props.selected || undefined}
      data-focused={props.focused || undefined}
      data-inaudible={inaudible || undefined}
      onDragOver={(event) => event.preventDefault()}
      onDrop={(event) => props.onDrop(event, track.id, track.kind)}
    >
      <TrackHeader {...props} trackWork={trackWork} inaudible={inaudible} />
      <TrackLane
        trackId={track.id}
        trackKind={track.kind}
        timeline={timeline}
        timebase={timebase}
        analyses={props.analyses}
        selectedClipIds={props.selectedClipIds}
        unavailableClipIds={props.unavailableClipIds}
        selected={props.selected}
        inaudible={inaudible}
        timelineWidth={props.timelineWidth}
        pixelsPerTick={props.pixelsPerTick}
        trackSize={trackSize}
        changeHighlightRange={props.changeHighlightRange}
        onDrop={props.onDrop}
        onContextMenu={props.onContextMenu}
        onDoubleClickLane={props.onDoubleClickLane}
        onSelect={props.onSelect}
        onMove={props.onMove}
        onTrim={props.onTrim}
        onFade={props.onFade}
        onAudioClipContextMenu={props.onAudioClipContextMenu}
        onMoveMidi={props.onMoveMidi}
        onTrimMidi={props.onTrimMidi}
        onOpenMidiEditor={props.onOpenMidiEditor}
        onMidiClipContextMenu={props.onMidiClipContextMenu}
      />
    </div>
  );
});
