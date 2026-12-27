import type {
  ArrangementMutationResult,
  AudioClip,
  ClipId,
  Marker,
  MidiClip,
  TrackId,
  TrackKind,
  WorkState,
} from '@/model/generated';
import { useActiveSessionSnapshot, useSessionApi } from '@/session';
import type { ContextMenuItem } from '@/shared/ui/ContextMenu';
import { notify } from '@/shared/notify';
import { countOffGridNotes, snapGridTicks, type SnapGrid } from '@/model/clip-grid';
import { clipDurationTicks } from '@/model/clip-time';
import { useCallback, useState, type MutableRefObject } from 'react';
import type { useTimelineEditor } from './useTimelineEditor';
import type { useTimelineRulerController } from './useTimelineRulerController';

interface UseTimelineContextMenusOptions {
  work: WorkState;
  editor: ReturnType<typeof useTimelineEditor>;
  ruler: ReturnType<typeof useTimelineRulerController>;
  openMidiEditor: (clipId: ClipId) => void;
  snap: SnapGrid;
  displayTickRef: MutableRefObject<number>;
  onOpenDevices: (trackId: TrackId) => void;
  addTrack: (kind: TrackKind) => Promise<ArrangementMutationResult | null>;
  deleteTrack: (trackId: TrackId) => void;
  createEmptyMidiClip: (trackId: TrackId, rawTick: number) => Promise<void>;
}

export function useTimelineContextMenus({
  work,
  editor,
  ruler,
  openMidiEditor,
  snap,
  displayTickRef,
  onOpenDevices,
  addTrack,
  deleteTrack,
  createEmptyMidiClip,
}: UseTimelineContextMenusOptions) {
  const api = useSessionApi();
  const activeSession = useActiveSessionSnapshot();
  const { commit, splitClip, splitMidiClip, mergeAudioClip, mergeMidiClip } = editor;
  const [contextMenu, setContextMenu] = useState<{
    x: number;
    y: number;
    items: ContextMenuItem[];
  } | null>(null);
  const closeContextMenu = useCallback(() => setContextMenu(null), []);

  const openRulerContextMenu = (event: React.MouseEvent<HTMLDivElement>, tick: number) => {
    event.preventDefault();
    setContextMenu({
      x: event.clientX,
      y: event.clientY,
      items: [
        { label: 'Add Marker Here', onClick: () => ruler.addMarkerAt(tick) },
        {
          label: 'Set Loop to Selection',
          onClick: ruler.setLoopToSelection,
          disabled: !ruler.timeSelection,
        },
        ...(ruler.punch
          ? [
              {
                label: 'Set Punch Range',
                onClick: ruler.punch.setToSelection,
                disabled: !ruler.timeSelection,
              },
            ]
          : []),
        { separator: true },
        {
          label: 'Clear Loop',
          onClick: () => ruler.clearRange('loop'),
          disabled: !work.loopRange.enabled,
        },
        ...(ruler.punch
          ? [
              {
                label: 'Clear Punch',
                onClick: () => ruler.clearRange('punch'),
                disabled: !work.punchRange,
              },
            ]
          : []),
      ],
    });
  };

  const openRangeContextMenu = (
    event: React.MouseEvent<HTMLDivElement>,
    range: 'loop' | 'punch',
  ) => {
    event.preventDefault();
    ruler.selectRange(range);
    setContextMenu({
      x: event.clientX,
      y: event.clientY,
      items: [
        {
          label: 'Delete',
          danger: true,
          onClick: () => {
            ruler.clearRange(range);
            ruler.clearSelectedRange();
          },
        },
      ],
    });
  };

  const openMarkerContextMenu = (event: React.MouseEvent, marker: Marker) => {
    event.preventDefault();
    ruler.selectMarker(marker.id);
    setContextMenu({
      x: event.clientX,
      y: event.clientY,
      items: [
        { label: 'Rename', onClick: () => ruler.renameMarker(marker) },
        { label: 'Delete', danger: true, onClick: () => ruler.removeMarker(marker) },
      ],
    });
  };

  const openAudioClipContextMenu = useCallback(
    (event: React.MouseEvent, clip: AudioClip) => {
      const { audioClips, timebase } = activeSession().session.arrangement;
      event.preventDefault();
      event.stopPropagation();
      setContextMenu({
        x: event.clientX,
        y: event.clientY,
        items: [
          {
            label: 'Split at Playhead',
            onClick: () => {
              closeContextMenu();
              void splitClip(clip, displayTickRef.current);
            },
          },
          {
            label: 'Duplicate',
            onClick: () => {
              closeContextMenu();
              void commit(api.duplicateAudioClip(clip.id));
            },
          },
          {
            label: clip.muted ? 'Unmute' : 'Mute',
            onClick: () => {
              closeContextMenu();
              void commit(api.updateAudioClip(clip.id, { muted: !clip.muted }));
            },
          },
          {
            label: clip.loopEnabled ? 'Disable Loop' : 'Enable Loop',
            onClick: () => {
              closeContextMenu();
              void commit(api.updateAudioClip(clip.id, { loopEnabled: !clip.loopEnabled }));
            },
          },
          {
            label: 'Merge with Previous',
            disabled: !audioClips.some(
              (item) =>
                item.id !== clip.id &&
                item.trackId === clip.trackId &&
                item.assetId === clip.assetId &&
                item.startTick + clipDurationTicks(item, timebase) === clip.startTick &&
                item.sourceRange.end === clip.sourceRange.start,
            ),
            onClick: () => {
              closeContextMenu();
              void mergeAudioClip(clip, 'previous');
            },
          },
          {
            label: 'Merge with Next',
            disabled: !audioClips.some(
              (item) =>
                item.id !== clip.id &&
                item.trackId === clip.trackId &&
                item.assetId === clip.assetId &&
                item.startTick === clip.startTick + clipDurationTicks(clip, timebase) &&
                item.sourceRange.start === clip.sourceRange.end,
            ),
            onClick: () => {
              closeContextMenu();
              void mergeAudioClip(clip, 'next');
            },
          },
          { separator: true },
          {
            label: 'Delete',
            danger: true,
            onClick: () => {
              closeContextMenu();
              void commit(api.removeTimelineClips([clip.id], []));
            },
          },
        ],
      });
    },
    [activeSession, api, closeContextMenu, commit, displayTickRef, mergeAudioClip, splitClip],
  );

  const openMidiClipContextMenu = useCallback(
    (event: React.MouseEvent, clip: MidiClip) => {
      const { midiClips, timebase } = activeSession().session.arrangement;
      event.preventDefault();
      event.stopPropagation();
      const gridTicks = snapGridTicks(snap, timebase);
      setContextMenu({
        x: event.clientX,
        y: event.clientY,
        items: [
          {
            label: 'Open MIDI Editor',
            onClick: () => {
              closeContextMenu();
              openMidiEditor(clip.id);
            },
          },
          {
            label: 'Split at Playhead',
            onClick: () => {
              closeContextMenu();
              void splitMidiClip(clip, displayTickRef.current);
            },
          },
          {
            label: 'Duplicate',
            onClick: () => {
              closeContextMenu();
              void commit(api.duplicateMidiClip(clip.id));
            },
          },
          {
            label: clip.muted ? 'Unmute' : 'Mute',
            onClick: () => {
              closeContextMenu();
              void commit(api.updateMidiClip(clip.id, { muted: !clip.muted }));
            },
          },
          {
            label: clip.loopEnabled ? 'Disable Loop' : 'Enable Loop',
            onClick: () => {
              closeContextMenu();
              void commit(api.updateMidiClip(clip.id, { loopEnabled: !clip.loopEnabled }));
            },
          },
          {
            label: 'Quantize',
            disabled: gridTicks === 0,
            onClick: () => {
              closeContextMenu();
              const offGrid = countOffGridNotes(clip.notes, gridTicks, clip.startTick);
              if (offGrid === 0) {
                notify.info('Notes are already on the grid');
                return;
              }
              void commit(
                api.quantizeMidiNotes(
                  clip.id,
                  clip.notes.map((note) => note.id),
                  gridTicks,
                ),
              ).then((next) => {
                if (next)
                  notify.success(
                    `Quantized ${offGrid} note${offGrid === 1 ? '' : 's'} to the grid`,
                  );
              });
            },
          },
          {
            label: 'Merge with Previous',
            disabled: !midiClips.some(
              (item) =>
                item.id !== clip.id &&
                item.trackId === clip.trackId &&
                item.startTick + item.durationTicks === clip.startTick,
            ),
            onClick: () => {
              closeContextMenu();
              void mergeMidiClip(clip, 'previous');
            },
          },
          {
            label: 'Merge with Next',
            disabled: !midiClips.some(
              (item) =>
                item.id !== clip.id &&
                item.trackId === clip.trackId &&
                item.startTick === clip.startTick + clip.durationTicks,
            ),
            onClick: () => {
              closeContextMenu();
              void mergeMidiClip(clip, 'next');
            },
          },
          { separator: true },
          {
            label: 'Delete',
            danger: true,
            onClick: () => {
              closeContextMenu();
              void commit(api.removeTimelineClips([], [clip.id]));
            },
          },
        ],
      });
    },
    [
      activeSession,
      api,
      closeContextMenu,
      commit,
      displayTickRef,
      mergeMidiClip,
      openMidiEditor,
      snap,
      splitMidiClip,
    ],
  );

  const openTrackAreaContextMenu = useCallback(
    (event: React.MouseEvent, trackId: TrackId | null, tick = 0) => {
      event.preventDefault();
      const track = trackId ? activeSession().readModel.tracksById.get(trackId) : undefined;
      if (trackId && !track) return;
      setContextMenu({
        x: event.clientX,
        y: event.clientY,
        items: [
          { label: 'Add Audio Track', onClick: () => void addTrack('audio') },
          { label: 'Add Instrument Track', onClick: () => void addTrack('instrument') },
          ...(track
            ? [
                { separator: true },
                ...(track.kind === 'instrument'
                  ? [
                      {
                        label: 'Insert MIDI Clip',
                        onClick: () => {
                          closeContextMenu();
                          void createEmptyMidiClip(track.id, tick);
                        },
                      },
                      { separator: true },
                    ]
                  : []),
                {
                  label: 'Open Devices',
                  onClick: () => onOpenDevices(track.id),
                },
                { separator: true },
                {
                  label: 'Delete Track',
                  danger: true,
                  onClick: () => deleteTrack(track.id),
                },
              ]
            : []),
        ],
      });
    },
    [activeSession, addTrack, closeContextMenu, createEmptyMidiClip, deleteTrack, onOpenDevices],
  );

  return {
    contextMenu,
    closeContextMenu,
    openRulerContextMenu,
    openRangeContextMenu,
    openMarkerContextMenu,
    openAudioClipContextMenu,
    openMidiClipContextMenu,
    openTrackAreaContextMenu,
  };
}
