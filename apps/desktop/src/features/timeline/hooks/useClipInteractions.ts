import type { EditorCommit } from './useTimelineEditor';
import { useCallback } from 'react';
import type { AudioClip, ClipId, MidiClip, TrackKind } from '@/model/generated';
import { useActiveSessionSnapshot, useSessionApi } from '@/session';
import { notify } from '@/shared/notify';
import { framesToTicks, ticksDeltaToFrames } from '@/model/timebase';
import { usePointerGesture } from '@/shared/hooks/usePointerGesture';
import { clipDurationTicks, midiClipDurationTicks } from '@/model/clip-time';
import type { TimelineTool } from '@/features/timeline/model/timeline-layout';
import {
  calculateAudioTrim,
  calculateMidiTrim,
  frameRangeEquals,
  type ClipMove,
  type MoveableClip,
} from '@/features/timeline/model/clip-interactions';
import {
  bindClipMoveGesture,
  readTrackRows,
  restoreClipElementStyle,
  restoreFadeHandleStyle,
} from './clipMoveGesture';
import { asClipId } from '@/model/ids';

interface ClipInteractionOptions {
  readSelectedClipIds: () => readonly ClipId[];
  setSelectedClipIds: (ids: ClipId[]) => void;
  tool: TimelineTool;
  pixelsPerTick: number;
  snapTick: (tick: number, temporaryOff?: boolean) => number;
  commit: EditorCommit;
  setSnapGuide: (tick: number | null) => void;
  onSplitToolUsed?: () => void;
}

export function useClipInteractions(options: ClipInteractionOptions) {
  const {
    readSelectedClipIds,
    setSelectedClipIds,
    tool,
    pixelsPerTick,
    snapTick,
    commit,
    setSnapGuide,
    onSplitToolUsed,
  } = options;
  const activeSession = useActiveSessionSnapshot();
  const commands = useSessionApi();
  const startGesture = usePointerGesture();
  const splitClip = useCallback(
    async (clip: AudioClip, tick: number) => {
      const { timebase } = activeSession().session.arrangement;
      const target = snapTick(tick);
      const end = clip.startTick + clipDurationTicks(clip, timebase);
      if (target <= clip.startTick || target >= end) {
        notify.info('Click inside the selected clip to split it');
        return;
      }
      const next = await commit(commands.splitAudioClip(clip.id, target));
      if (next) {
        setSelectedClipIds((next.createdEntityIds.audioClips ?? []).map(asClipId));
      }
    },
    [activeSession, commands, commit, setSelectedClipIds, snapTick],
  );

  const splitMidiClip = useCallback(
    async (clip: MidiClip, tick: number) => {
      const target = snapTick(tick);
      const end = clip.startTick + midiClipDurationTicks(clip);
      if (target <= clip.startTick || target >= end) {
        notify.info('Click inside the selected MIDI clip to split it');
        return;
      }
      await commit(commands.splitMidiClip(clip.id, target));
    },
    [commands, commit, snapTick],
  );

  const beginClipMove = useCallback(
    (
      event: React.PointerEvent<HTMLButtonElement>,
      clip: MoveableClip,
      selected: readonly MoveableClip[],
      kind: TrackKind,
      duplicateAnchor: 'selection' | 'pending',
      onDuplicate: (anchor: number) => void,
      onMove: (moves: ClipMove[]) => void,
    ) => {
      const { tracks } = activeSession().session.arrangement;
      bindClipMoveGesture({
        event,
        clip,
        selected,
        kind,
        duplicateAnchor,
        pixelsPerTick,
        snapTick,
        trackRows: readTrackRows(clip.trackId),
        trackIds: tracks.map((track) => track.id),
        trackAcceptsKind: (trackId, trackKind) =>
          tracks.some((track) => track.id === trackId && track.kind === trackKind),
        setSnapGuide,
        startGesture,
        onDuplicate,
        onMove,
      });
    },
    [activeSession, pixelsPerTick, setSnapGuide, snapTick, startGesture],
  );

  const beginMove = useCallback(
    (event: React.PointerEvent<HTMLButtonElement>, clip: AudioClip) => {
      if ((event.target as HTMLElement).closest('[data-clip-handle]')) return;
      if (tool === 'split') {
        const bounds = event.currentTarget.getBoundingClientRect();
        void splitClip(clip, clip.startTick + (event.clientX - bounds.left) / pixelsPerTick).then(
          () => onSplitToolUsed?.(),
        );
        return;
      }
      const selectedClipIds = readSelectedClipIds();
      let movingIds = selectedClipIds.includes(clip.id) ? [...selectedClipIds] : [clip.id];
      if (event.ctrlKey) {
        movingIds = selectedClipIds.includes(clip.id)
          ? selectedClipIds.filter((id) => id !== clip.id)
          : [...selectedClipIds, clip.id];
        setSelectedClipIds(movingIds);
        if (!movingIds.includes(clip.id)) return;
      } else if (!selectedClipIds.includes(clip.id)) {
        setSelectedClipIds([clip.id]);
      }

      const { audioClips } = activeSession().session.arrangement;
      const selected = audioClips.filter((item) => movingIds.includes(item.id));
      beginClipMove(
        event,
        clip,
        selected,
        'audio',
        'selection',
        (anchor) => void commit(commands.pasteTimelineClips(movingIds, [], anchor)),
        (moves) => void commit(commands.moveAudioClips(moves)),
      );
    },
    [
      activeSession,
      beginClipMove,
      commands,
      commit,
      onSplitToolUsed,
      pixelsPerTick,
      readSelectedClipIds,
      setSelectedClipIds,
      splitClip,
      tool,
    ],
  );

  const beginMidiMove = useCallback(
    (event: React.PointerEvent<HTMLButtonElement>, clip: MidiClip) => {
      if (tool === 'split') {
        const bounds = event.currentTarget.getBoundingClientRect();
        void splitMidiClip(
          clip,
          clip.startTick + (event.clientX - bounds.left) / pixelsPerTick,
        ).then(() => onSplitToolUsed?.());
        return;
      }
      const { midiClips } = activeSession().session.arrangement;
      const selectedClipIds = readSelectedClipIds();
      let movingIds = selectedClipIds.includes(clip.id)
        ? selectedClipIds.filter((id) => midiClips.some((item) => item.id === id))
        : [clip.id];
      if (event.ctrlKey) {
        movingIds = selectedClipIds.includes(clip.id)
          ? selectedClipIds.filter(
              (id) => id !== clip.id && midiClips.some((item) => item.id === id),
            )
          : [...selectedClipIds.filter((id) => midiClips.some((item) => item.id === id)), clip.id];
        setSelectedClipIds(movingIds);
        if (!movingIds.includes(clip.id)) return;
      } else if (!selectedClipIds.includes(clip.id)) {
        setSelectedClipIds([clip.id]);
      }
      const selected = midiClips.filter((item) => movingIds.includes(item.id));
      beginClipMove(
        event,
        clip,
        selected,
        'instrument',
        'pending',
        (anchor) => void commit(commands.pasteTimelineClips([], movingIds, anchor)),
        (moves) => void commit(commands.moveMidiClips(moves)),
      );
    },
    [
      activeSession,
      beginClipMove,
      commands,
      commit,
      onSplitToolUsed,
      pixelsPerTick,
      readSelectedClipIds,
      setSelectedClipIds,
      splitMidiClip,
      tool,
    ],
  );

  const beginMidiTrim = useCallback(
    (event: React.PointerEvent<HTMLSpanElement>, clip: MidiClip, side: 'left' | 'right') => {
      event.stopPropagation();
      const element = event.currentTarget.parentElement as HTMLButtonElement;
      const originX = event.clientX;
      const originStart = clip.startTick;
      const originDuration = midiClipDurationTicks(clip);
      const originLeft = element.style.left;
      const originWidth = element.style.width;
      let startTick = originStart;
      let durationTicks = originDuration;
      const move = (pointer: PointerEvent) => {
        const result = calculateMidiTrim(
          clip,
          side,
          (pointer.clientX - originX) / pixelsPerTick,
          snapTick,
          pointer.altKey,
        );
        startTick = result.startTick;
        durationTicks = result.durationTicks;
        element.style.left = `${startTick * pixelsPerTick}px`;
        element.style.width = `${Math.max(24, durationTicks * pixelsPerTick)}px`;
        setSnapGuide(side === 'left' ? startTick : startTick + durationTicks);
      };
      const finish = () => {
        element.style.left = originLeft;
        element.style.width = originWidth;
        setSnapGuide(null);
        if (startTick === originStart && durationTicks === originDuration) return;
        void commit(commands.trimMidiClip(clip.id, startTick, durationTicks));
      };
      startGesture(event, {
        onMove: move,
        onEnd: finish,
        onCancel: () => restoreClipElementStyle(element, originLeft, originWidth, setSnapGuide),
      });
    },
    [commands, commit, pixelsPerTick, setSnapGuide, snapTick, startGesture],
  );

  const beginTrim = useCallback(
    (
      event: React.PointerEvent<HTMLSpanElement>,
      clip: AudioClip,
      side: 'left' | 'right',
      sourceFrames: number,
    ) => {
      event.stopPropagation();
      if (clip.loopEnabled && side === 'left') {
        notify.info('Disable Clip Loop before trimming the source start');
        return;
      }
      const { timebase } = activeSession().session.arrangement;
      const element = event.currentTarget.parentElement as HTMLButtonElement;
      const originX = event.clientX;
      const originStart = clip.startTick;
      const originRange = clip.sourceRange;
      const originLeft = element.style.left;
      const originWidth = element.style.width;
      let startTick = originStart;
      let range = originRange;
      let duration = clip.timelineDuration.frames;
      const move = (pointer: PointerEvent) => {
        const result = calculateAudioTrim(
          clip,
          side,
          (pointer.clientX - originX) / pixelsPerTick,
          sourceFrames,
          timebase,
          snapTick,
          pointer.altKey,
        );
        startTick = result.startTick;
        range = result.range;
        duration = result.durationFrames;
        element.style.left = `${startTick * pixelsPerTick}px`;
        element.style.width = `${Math.max(24, result.widthTicks * pixelsPerTick)}px`;
        setSnapGuide(side === 'left' ? startTick : startTick + result.widthTicks);
      };
      const finish = () => {
        element.style.left = originLeft;
        element.style.width = originWidth;
        setSnapGuide(null);
        if (clip.loopEnabled && duration !== clip.timelineDuration.frames) {
          void commit(
            commands.updateAudioClip(clip.id, {
              timelineDuration: { frames: duration, sampleRate: clip.sourceSampleRate },
            }),
          );
        } else if (startTick !== originStart || !frameRangeEquals(range, originRange)) {
          void commit(commands.trimAudioClip(clip.id, startTick, range));
        }
      };
      startGesture(event, {
        onMove: move,
        onEnd: finish,
        onCancel: () => restoreClipElementStyle(element, originLeft, originWidth, setSnapGuide),
      });
    },
    [activeSession, commands, commit, pixelsPerTick, setSnapGuide, snapTick, startGesture],
  );

  const mergeAudioClip = useCallback(
    async (clip: AudioClip, direction: 'next' | 'previous') => {
      const { audioClips, timebase } = activeSession().session.arrangement;
      const clipEndTick = clip.startTick + clipDurationTicks(clip, timebase);
      const adjacent = audioClips.find(
        (item) =>
          item.id !== clip.id &&
          item.trackId === clip.trackId &&
          item.assetId === clip.assetId &&
          (direction === 'next'
            ? item.startTick === clipEndTick && item.sourceRange.start === clip.sourceRange.end
            : item.startTick + clipDurationTicks(item, timebase) === clip.startTick &&
              item.sourceRange.end === clip.sourceRange.start),
      );
      if (!adjacent) {
        notify.info('No adjacent clip to merge with');
        return;
      }
      const target = direction === 'next' ? clip : adjacent;
      const second = direction === 'next' ? adjacent : clip;
      await commit(commands.mergeAudioClips(target.id, second.id));
    },
    [activeSession, commands, commit],
  );

  const mergeMidiClip = useCallback(
    async (clip: MidiClip, direction: 'next' | 'previous') => {
      const { midiClips } = activeSession().session.arrangement;
      const clipEndTick = clip.startTick + midiClipDurationTicks(clip);
      const adjacent = midiClips.find(
        (item) =>
          item.id !== clip.id &&
          item.trackId === clip.trackId &&
          (direction === 'next'
            ? item.startTick === clipEndTick
            : item.startTick + midiClipDurationTicks(item) === clip.startTick),
      );
      if (!adjacent) {
        notify.info('No adjacent MIDI clip to merge with');
        return;
      }
      const target = direction === 'next' ? clip : adjacent;
      const shifted = direction === 'next' ? adjacent : clip;
      await commit(commands.mergeMidiClips(target.id, shifted.id));
    },
    [activeSession, commands, commit],
  );

  const beginFade = useCallback(
    (event: React.PointerEvent<HTMLSpanElement>, clip: AudioClip, side: 'in' | 'out') => {
      event.stopPropagation();
      const { timebase } = activeSession().session.arrangement;
      const handle = event.currentTarget;
      const originX = event.clientX;
      const origin = side === 'in' ? clip.fadeIn.frames : clip.fadeOut.frames;
      const originLeft = handle.style.left;
      const anchorTick =
        side === 'in'
          ? clip.startTick
          : clip.startTick +
            framesToTicks(clip.timelineDuration.frames, clip.sourceSampleRate, timebase);
      let frames = origin;
      const move = (pointer: PointerEvent) => {
        const delta = ticksDeltaToFrames(
          anchorTick,
          (pointer.clientX - originX) / pixelsPerTick,
          clip.sourceSampleRate,
          timebase,
        );
        frames = Math.min(
          clip.timelineDuration.frames,
          Math.max(0, side === 'in' ? origin + delta : origin - delta),
        );
        handle.style.left = `${side === 'in' ? (frames / clip.timelineDuration.frames) * 100 : 100 - (frames / clip.timelineDuration.frames) * 100}%`;
      };
      const finish = () => {
        handle.style.left = originLeft;
        const value = { frames, sampleRate: clip.sourceSampleRate };
        void commit(
          commands.updateAudioClip(clip.id, side === 'in' ? { fadeIn: value } : { fadeOut: value }),
        );
      };
      startGesture(event, {
        onMove: move,
        onEnd: finish,
        onCancel: () => restoreFadeHandleStyle(handle, originLeft),
      });
    },
    [activeSession, commands, commit, pixelsPerTick, startGesture],
  );

  return {
    splitClip,
    splitMidiClip,
    beginMove,
    beginMidiMove,
    beginMidiTrim,
    beginTrim,
    beginFade,
    mergeAudioClip,
    mergeMidiClip,
  };
}
