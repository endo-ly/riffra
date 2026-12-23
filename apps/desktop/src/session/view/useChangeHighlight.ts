import { useMemo } from 'react';
import type { HistoryDiff, MidiClip, NoteValue, TrackId } from '@/model/generated';
import { resolveHistorySelection } from '@/model/revision-rows';
import { rescaleTick } from '@/model/timebase';
import { selectCanonical } from '../mirror/selectors';
import { historyDiffTarget } from '../query/keys';
import { useSessionQuery } from '../query/useSessionQuery';
import { useMirror, useView } from '../session-context';
import { showsChangeHighlight } from './types';

interface TickSpan {
  startTick: number;
  endTick: number;
}

interface ChangeHighlightNote {
  startTick: number;
  durationTicks: number;
  pitch: number;
  velocity: number;
  channel: number;
}

export interface ChangeHighlight {
  range: TickSpan;
  trackId: TrackId | null;
  afterNotes: ChangeHighlightNote[];
  beforeNotes: ChangeHighlightNote[];
}

export interface MidiClipBeforeNote {
  key: string;
  startTick: number;
  durationTicks: number;
  pitch: number;
}

const EMPTY_NOTE_IDS: ReadonlySet<string> = new Set();
const EMPTY_BEFORE_NOTES: MidiClipBeforeNote[] = [];

function rescaleNote(note: NoteValue, fromPpq: number, toPpq: number): ChangeHighlightNote {
  return {
    startTick: rescaleTick(note.startTick, fromPpq, toPpq),
    durationTicks: Math.max(1, rescaleTick(note.durationTicks, fromPpq, toPpq)),
    pitch: note.pitch,
    velocity: note.velocity,
    channel: note.channel,
  };
}

function noteGeometryChanged(before: ChangeHighlightNote, after: ChangeHighlightNote): boolean {
  return (
    before.startTick !== after.startTick ||
    before.durationTicks !== after.durationTicks ||
    before.pitch !== after.pitch
  );
}

function highlightGroup(
  diff: HistoryDiff,
  groupIndex: number,
  sessionPpq: number,
): ChangeHighlight | null {
  const group = diff.groups[groupIndex];
  if (!group) return null;

  const afterNotes: ChangeHighlightNote[] = [];
  const beforeNotes: ChangeHighlightNote[] = [];

  if (group.trackId !== null) {
    for (const changeIndex of group.changes) {
      const change = diff.changes[changeIndex];
      if (!change || change.subject.kind !== 'note' || change.subject.trackId !== group.trackId) {
        continue;
      }
      const before = change.subject.before
        ? rescaleNote(change.subject.before, diff.ppq, sessionPpq)
        : null;
      const after = change.subject.after
        ? rescaleNote(change.subject.after, diff.ppq, sessionPpq)
        : null;
      if (after) {
        afterNotes.push(after);
      }
      if (before && (!after || noteGeometryChanged(before, after))) {
        beforeNotes.push(before);
      }
    }
  }

  return {
    range: {
      startTick: rescaleTick(group.range.startTick, diff.ppq, sessionPpq),
      endTick: rescaleTick(group.range.endTick, diff.ppq, sessionPpq),
    },
    trackId: group.trackId,
    afterNotes,
    beforeNotes,
  };
}

/**
 * Derives the active timeline/MIDI highlight from the selected change group while
 * the History or MIDI editor tab is open.
 */
export function useChangeHighlight(): ChangeHighlight | null {
  const sessionPpq = useMirror(
    (mirror) => selectCanonical(mirror)?.session.arrangement.timebase.ppq ?? null,
  );
  const unreflected = useMirror((mirror) => selectCanonical(mirror)?.history.unreflected ?? false);
  const shown = useView((view) => showsChangeHighlight(view.workspace.lower));
  const expandedRuns = useView((view) => view.historyUi.expandedRuns);
  const selectedRowId = useView((view) => view.historyUi.selectedRowId);
  const groupIndex = useView((view) => view.historyUi.selectedGroupIndex);
  const active = shown && selectedRowId !== null && groupIndex !== null;

  const { data: list } = useSessionQuery('historyList', { enabled: active });
  const target = useMemo(
    () =>
      active
        ? historyDiffTarget(
            resolveHistorySelection(list, { expandedRuns, unreflected, selectedRowId }).selectedRow,
          )
        : null,
    [active, list, expandedRuns, unreflected, selectedRowId],
  );
  const { data: diff } = useSessionQuery(target);

  return useMemo(
    () =>
      diff && groupIndex !== null && sessionPpq !== null
        ? highlightGroup(diff, groupIndex, sessionPpq)
        : null,
    [diff, groupIndex, sessionPpq],
  );
}

/** Maps a track-level change highlight to clip-relative note outlines and dashed ghosts. */
export function matchMidiClipChangeHighlight(
  highlight: ChangeHighlight | null,
  clip: MidiClip | null,
): {
  highlightedNoteIds: ReadonlySet<string>;
  beforeNotes: MidiClipBeforeNote[];
} {
  if (!highlight || !clip || highlight.trackId === null || clip.trackId !== highlight.trackId) {
    return { highlightedNoteIds: EMPTY_NOTE_IDS, beforeNotes: EMPTY_BEFORE_NOTES };
  }

  const afterKeys = new Set(
    highlight.afterNotes.map(
      (note) => `${note.startTick - clip.startTick}:${note.pitch}:${note.durationTicks}`,
    ),
  );
  const highlightedNoteIds = new Set<string>();
  for (const note of clip.notes) {
    if (afterKeys.has(`${note.startTick}:${note.note}:${note.durationTicks}`)) {
      highlightedNoteIds.add(note.id);
    }
  }

  const beforeNotes: MidiClipBeforeNote[] = [];
  highlight.beforeNotes.forEach((note, index) => {
    const startTick = note.startTick - clip.startTick;
    const endTick = startTick + note.durationTicks;
    if (endTick <= 0 || startTick >= clip.durationTicks) return;
    const clampedStart = Math.max(0, startTick);
    const clampedDuration = Math.max(1, Math.min(clip.durationTicks, endTick) - clampedStart);
    beforeNotes.push({
      key: `${clampedStart}:${note.pitch}:${clampedDuration}:${index}`,
      startTick: clampedStart,
      durationTicks: clampedDuration,
      pitch: note.pitch,
    });
  });

  return { highlightedNoteIds, beforeNotes };
}
