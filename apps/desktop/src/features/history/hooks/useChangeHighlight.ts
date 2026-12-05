import { useMemo } from 'react';
import { useShallow } from 'zustand/react/shallow';
import { rescaleTick } from '@/features/history/model/change-label';
import { buildRevisionRows } from '@/features/history/model/revision-rows';
import type { MidiClip, NoteValue } from '@/model/generated';
import { useSession } from '@/session/session-context';
import { historyDiffCacheKey } from '@/session/slices/history';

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
  trackId: string | null;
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

/**
 * Derives the active timeline/MIDI highlight from the selected change group while
 * the History or MIDI editor tab is open.
 */
export function useChangeHighlight(): ChangeHighlight | null {
  const {
    sessionPpq,
    lowerView,
    lowerCollapsed,
    list,
    expandedRuns,
    selectedRowId,
    selectedGroupIndex,
    diffCache,
  } = useSession(
    useShallow((state) => ({
      sessionPpq: state.project.boot?.canonical.session.arrangement.timebase.ppq ?? null,
      lowerView: state.workspace.lower.view,
      lowerCollapsed: state.workspace.lower.collapsed,
      list: state.history.list,
      expandedRuns: state.history.expandedRuns,
      selectedRowId: state.history.selectedRowId,
      selectedGroupIndex: state.history.selectedGroupIndex,
      diffCache: state.history.diffCache,
    })),
  );

  return useMemo(() => {
    if (
      (lowerView !== 'history' && lowerView !== 'midiEditor') ||
      lowerCollapsed ||
      sessionPpq === null ||
      !list ||
      selectedRowId === null ||
      selectedGroupIndex === null
    ) {
      return null;
    }

    const rows = buildRevisionRows(list, expandedRuns);
    const selectedRow = rows.find((row) => row.id === selectedRowId);
    if (!selectedRow || selectedRow.diff.fromNumber === null) return null;

    const diff = diffCache[historyDiffCacheKey(selectedRow.diff.fromNumber, selectedRow.diff.to)];
    if (!diff) return null;

    const group = diff.groups[selectedGroupIndex];
    if (!group) return null;

    const range: TickSpan = {
      startTick: rescaleTick(group.range.startTick, diff.ppq, sessionPpq),
      endTick: rescaleTick(group.range.endTick, diff.ppq, sessionPpq),
    };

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
      range,
      trackId: group.trackId,
      afterNotes,
      beforeNotes,
    };
  }, [
    lowerView,
    lowerCollapsed,
    sessionPpq,
    list,
    expandedRuns,
    selectedRowId,
    selectedGroupIndex,
    diffCache,
  ]);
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
  for (let index = 0; index < highlight.beforeNotes.length; index++) {
    const note = highlight.beforeNotes[index];
    const startTick = note.startTick - clip.startTick;
    const endTick = startTick + note.durationTicks;
    if (endTick <= 0 || startTick >= clip.durationTicks) continue;
    const clampedStart = Math.max(0, startTick);
    const clampedDuration = Math.max(1, Math.min(clip.durationTicks, endTick) - clampedStart);
    beforeNotes.push({
      key: `${clampedStart}:${note.pitch}:${clampedDuration}:${index}`,
      startTick: clampedStart,
      durationTicks: clampedDuration,
      pitch: note.pitch,
    });
  }

  return { highlightedNoteIds, beforeNotes };
}
