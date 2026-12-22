import type { CreativeSession, HistoryList } from '@/model/generated';
import { buildHistoryRows } from '@/model/revision-rows';
import { selectCanonical } from '../mirror/selectors';
import type { HostMirrorState } from '../mirror/types';
import {
  initialHistoryUi,
  initialProjectWorkspace,
  isHistoryOpen,
  type HistoryUiState,
  type ViewState,
  type WorkspaceState,
} from './types';

/** Drops what the edited session no longer contains. */
function reconcileWorkspace(
  workspace: WorkspaceState,
  session: CreativeSession,
  previousSession: CreativeSession,
): WorkspaceState {
  let { selection, focusedTrackId, lower } = workspace;
  const { tracks, audioClips, midiClips, mixer } = session.arrangement;
  const currentSelection = selection;
  const invalidSelection =
    (currentSelection.kind === 'track' &&
      !tracks.some((track) => track.id === currentSelection.trackId)) ||
    (currentSelection.kind === 'bus' &&
      !mixer.buses.some((bus) => bus.id === currentSelection.busId));
  if (
    currentSelection.kind === 'clips' &&
    (audioClips !== previousSession.arrangement.audioClips ||
      midiClips !== previousSession.arrangement.midiClips)
  ) {
    const remaining = new Set([...audioClips, ...midiClips].map((clip) => clip.id));
    const clipIds = currentSelection.clipIds.filter((id) => remaining.has(id));
    if (clipIds.length !== currentSelection.clipIds.length)
      selection = clipIds.length ? { kind: 'clips', clipIds } : { kind: 'none' };
  }
  if (invalidSelection) {
    selection = { kind: 'none' };
    if (lower.view === 'devices')
      lower = { ...lower, view: 'closed', collapsed: false, maximized: false };
  }
  if (focusedTrackId && !tracks.some((track) => track.id === focusedTrackId)) focusedTrackId = null;
  if (lower.activeMidiClipId && !midiClips.some((clip) => clip.id === lower.activeMidiClipId)) {
    lower = { ...lower, activeMidiClipId: null };
    if (lower.view === 'midiEditor')
      lower = { ...lower, view: 'closed', collapsed: false, maximized: false };
  }
  return selection === workspace.selection &&
    focusedTrackId === workspace.focusedTrackId &&
    lower === workspace.lower
    ? workspace
    : { ...workspace, selection, focusedTrackId, lower };
}

/** Keeps the local UI consistent with a mirror change. */
export function reconcileView(
  view: ViewState,
  previous: HostMirrorState,
  next: HostMirrorState,
): ViewState {
  if (previous.projectScope.generation !== next.projectScope.generation)
    return {
      workspace: { ...view.workspace, ...initialProjectWorkspace() },
      historyUi: initialHistoryUi(),
    };
  const canonical = selectCanonical(next);
  const previousCanonical = selectCanonical(previous);
  if (!canonical || !previousCanonical || canonical === previousCanonical) return view;
  const workspace =
    canonical.session === previousCanonical.session
      ? view.workspace
      : reconcileWorkspace(view.workspace, canonical.session, previousCanonical.session);
  const { head } = canonical.history;
  const unread =
    head.number > previousCanonical.history.head.number &&
    head.origin !== 'person' &&
    !isHistoryOpen(workspace.lower);
  const historyUi =
    unread && !view.historyUi.hasUnreadRevisions
      ? { ...view.historyUi, hasUnreadRevisions: true }
      : view.historyUi;
  return workspace === view.workspace && historyUi === view.historyUi
    ? view
    : { workspace, historyUi };
}

/**
 * Moves the History selection onto a newly read list: a selected head follows
 * the new head, and any other row stays on the revision it showed.
 */
export function followHistoryList(
  historyUi: HistoryUiState,
  previousList: HistoryList | null,
  nextList: HistoryList,
  unreflected: boolean,
): HistoryUiState {
  const { expandedRuns, selectedRowId } = historyUi;
  const rowsOf = (list: HistoryList) => buildHistoryRows(list, { expandedRuns, unreflected });
  const previousRows = previousList ? rowsOf(previousList) : [];
  const previousRow = previousRows.find((row) => row.id === selectedRowId);
  const previousHeadRowId = previousRows.find((row) => row.kind !== 'unreflected')?.id ?? null;
  const nextRows = rowsOf(nextList);

  let nextRow = nextRows[0];
  if (selectedRowId !== null && selectedRowId !== previousHeadRowId) {
    const exact = nextRows.find((row) => row.id === selectedRowId);
    const containing =
      previousRow && previousRow.kind !== 'unreflected'
        ? nextRows.find(
            (row) =>
              row.kind !== 'unreflected' &&
              row.revisions.some((revision) => revision.number === previousRow.revision.number),
          )
        : undefined;
    nextRow = exact ?? containing ?? nextRow;
  }
  const nextRowId = nextRow?.id ?? null;
  const diffChanged =
    previousRow?.diff.fromNumber !== nextRow?.diff.fromNumber ||
    previousRow?.diff.to !== nextRow?.diff.to;
  if (nextRowId === selectedRowId && !diffChanged) return historyUi;
  return {
    ...historyUi,
    selectedRowId: nextRowId,
    selectedGroupIndex: diffChanged ? null : historyUi.selectedGroupIndex,
  };
}
