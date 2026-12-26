import { useCallback, useLayoutEffect, useRef, useState } from 'react';
import type { TrackId, TrackKind } from '@/model/generated';
import { ticksPerBar } from '@/model/timebase';
import {
  useActiveSessionSnapshot,
  useSessionActions,
  useSessionApi,
  useSessionCommand,
  useSessionSnapshot,
} from '@/session';
import { HostConnectionChangedError } from '@/native/invoke';
import { notify } from '@/shared/notify';
import { reorderTargetIndex } from '@/features/timeline/model/timeline-layout';

/** Track edit that needs the user's confirmation before it runs. */
export interface WorkspaceConfirmRequest {
  title: string;
  message: string;
  confirmLabel?: string;
  danger?: boolean;
  onConfirm: () => void;
}

interface TrackOperationOptions {
  snapTick(rawTick: number): number;
  timeSelection: { startTick: number; endTick: number } | null;
  clearTimeSelection(): void;
}

/** Track creation, deletion and reordering for the timeline. */
export function useTimelineTrackOperations({
  snapTick,
  timeSelection,
  clearTimeSelection,
}: TrackOperationOptions) {
  const api = useSessionApi();
  const snapshot = useSessionSnapshot();
  const activeSession = useActiveSessionSnapshot();
  const commit = useSessionCommand();
  const { openMidiEditor } = useSessionActions().workspace;
  const [confirmRequest, setConfirmRequest] = useState<WorkspaceConfirmRequest | null>(null);
  // The time selection changes on every frame of a ruler drag, so the handlers
  // the Track rows hold read it here instead of being rebuilt with it.
  const timeSelectionRef = useRef(timeSelection);
  useLayoutEffect(() => {
    timeSelectionRef.current = timeSelection;
  }, [timeSelection]);

  const addTrack = useCallback(
    (kind: TrackKind) => {
      const { tracks } = activeSession().session.arrangement;
      return commit(
        api.addTrack(
          `${kind === 'audio' ? 'Audio' : 'Instrument'} ${tracks.filter((track) => track.kind === kind).length + 1}`,
          kind,
        ),
      );
    },
    [activeSession, api, commit],
  );

  const createEmptyMidiClip = useCallback(
    async (trackId: TrackId, rawTick: number) => {
      const { session, readModel } = activeSession();
      if (readModel.tracksById.get(trackId)?.kind !== 'instrument') return;
      const selected = timeSelectionRef.current;
      const startTick = selected ? selected.startTick : snapTick(rawTick);
      const durationTicks = Math.max(
        1,
        selected
          ? selected.endTick - selected.startTick
          : ticksPerBar(session.arrangement.timebase),
      );
      const next = await commit(api.createMidiClip(trackId, startTick, durationTicks));
      if (!next) return;
      const createdId = next.createdEntityIds.midiClips?.[0];
      const created = next.canonical.session.arrangement.midiClips.find(
        (clip) => clip.id === createdId,
      );
      if (!created) return;
      clearTimeSelection();
      openMidiEditor(created.id);
    },
    [activeSession, api, clearTimeSelection, commit, openMidiEditor, snapTick],
  );

  const performDeleteTrack = useCallback(
    async (trackId: TrackId) => {
      const { mirror, view } = snapshot();
      const origin = mirror.projectScope;
      const track = activeSession().readModel.tracksById.get(trackId);
      if (
        view.workspace.focusedTrackId === trackId &&
        track?.kind === 'instrument' &&
        track.instrument
      ) {
        try {
          await api.panicMidiTrack(trackId);
        } catch (error) {
          if (error instanceof HostConnectionChangedError) return;
          notify.error('MIDI panic failed', { cause: error });
        }
      }
      if (snapshot().mirror.projectScope !== origin) return;
      await commit(api.removeTrack(trackId));
    },
    [activeSession, api, commit, snapshot],
  );

  const deleteTrack = useCallback(
    (trackId: TrackId) => {
      const { tracksById, clipsByTrack } = activeSession().readModel;
      const track = tracksById.get(trackId);
      if (!track) return;
      const clips = clipsByTrack.get(trackId);
      const clipCount = clips ? clips.audio.length + clips.midi.length : 0;
      const clipDetail = clipCount
        ? ` This also removes ${clipCount} Clip${clipCount === 1 ? '' : 's'} from the Timeline.`
        : '';
      setConfirmRequest({
        title: `Delete ${track.name}`,
        message: `${clipDetail}\n\nSource assets will be kept.`,
        confirmLabel: 'Delete Track',
        danger: true,
        onConfirm: () => {
          setConfirmRequest(null);
          void performDeleteTrack(trackId);
        },
      });
    },
    [activeSession, performDeleteTrack],
  );

  const reorderTrack = useCallback(
    (sourceTrackId: TrackId, targetIndex: number, insertAfter: boolean) => {
      const { tracks } = activeSession().session.arrangement;
      const sourceIndex = tracks.findIndex((track) => track.id === sourceTrackId);
      if (sourceIndex < 0 || sourceIndex === targetIndex) return;
      void commit(
        api.reorderTrack(sourceTrackId, reorderTargetIndex(sourceIndex, targetIndex, insertAfter)),
      );
    },
    [activeSession, api, commit],
  );

  return {
    addTrack,
    createEmptyMidiClip,
    deleteTrack,
    reorderTrack,
    confirmRequest,
    dismissConfirm: () => setConfirmRequest(null),
  };
}
