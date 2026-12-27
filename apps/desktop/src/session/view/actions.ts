import { automationOwner } from '@/model/automation';
import type { EditorSelection } from '@/model/editor-selection';
import type { AutomationTarget, ClipId, HistoryList, TrackId } from '@/model/generated';
import type { HostOutput } from '@/native/output/host-output';
import { buildHistoryRows } from '@/model/revision-rows';
import { saveDevicePreference } from './device-preferences';
import { selectSession } from '../mirror/selectors';
import type { HostMirrorState } from '../mirror/types';
import {
  isHistoryOpen,
  showsChangeHighlight,
  type HistoryUiState,
  type LowerAreaState,
  type LowerPanelView,
  type ShowcaseFrame,
  type ViewState,
  type WorkspaceState,
  type WorkspaceViewMode,
} from './types';
import type { ColorMode } from '@riffra/visual-renderer';

/** Applies a pure view transition, given the current mirror. */
export type UpdateView = (recipe: (view: ViewState, mirror: HostMirrorState) => ViewState) => void;

function withWorkspace(view: ViewState, patch: Partial<WorkspaceState>): ViewState {
  return { ...view, workspace: { ...view.workspace, ...patch } };
}

export function withHistoryUi(view: ViewState, historyUi: HistoryUiState): ViewState {
  return historyUi === view.historyUi ? view : { ...view, historyUi };
}

/** Opening History reads its revisions; leaving the highlight panels drops the highlighted change. */
function withLower(view: ViewState, patch: Partial<LowerAreaState>): ViewState {
  const previous = view.workspace.lower;
  const lower = { ...previous, ...patch };
  let { historyUi } = view;
  if (isHistoryOpen(lower) && !isHistoryOpen(previous) && historyUi.hasUnreadRevisions)
    historyUi = { ...historyUi, hasUnreadRevisions: false };
  if (
    !showsChangeHighlight(lower) &&
    showsChangeHighlight(previous) &&
    historyUi.selectedGroupIndex !== null
  )
    historyUi = { ...historyUi, selectedGroupIndex: null };
  return { workspace: { ...view.workspace, lower }, historyUi };
}

export function selectHistoryRow(historyUi: HistoryUiState, rowId: string): HistoryUiState {
  return historyUi.selectedRowId === rowId
    ? historyUi
    : { ...historyUi, selectedRowId: rowId, selectedGroupIndex: null };
}

/** Expands or collapses a run of revisions, keeping the selection on the same revision. */
export function toggleHistoryRun(
  historyUi: HistoryUiState,
  list: HistoryList,
  unreflected: boolean,
  runKey: string,
): HistoryUiState {
  const { expandedRuns, selectedRowId } = historyUi;
  const isExpanded = expandedRuns.includes(runKey);
  const nextExpandedRuns = isExpanded
    ? expandedRuns.filter((key) => key !== runKey)
    : [...expandedRuns, runKey];

  let nextRowId = selectedRowId;
  if (!isExpanded && selectedRowId === runKey) {
    const rows = buildHistoryRows(list, { expandedRuns: nextExpandedRuns, unreflected });
    nextRowId =
      rows.find((row) => row.kind !== 'unreflected' && row.runKey === runKey)?.id ?? selectedRowId;
  } else if (isExpanded) {
    const rows = buildHistoryRows(list, { expandedRuns, unreflected });
    const row = rows.find((candidate) => candidate.id === selectedRowId);
    if (row && row.kind !== 'unreflected' && row.runKey === runKey) nextRowId = runKey;
  }

  return {
    ...historyUi,
    expandedRuns: nextExpandedRuns,
    selectedRowId: nextRowId,
    selectedGroupIndex: nextRowId === selectedRowId ? historyUi.selectedGroupIndex : null,
  };
}

function withoutTrackTarget(
  trackTargets: WorkspaceState['automation']['trackTargets'],
  id: TrackId,
) {
  const next = { ...trackTargets };
  delete next[id];
  return next;
}

export function createWorkspaceActions(update: UpdateView, output: HostOutput | null) {
  const patch = (next: Partial<WorkspaceState>) => update((view) => withWorkspace(view, next));
  const lower = (next: Partial<LowerAreaState>) => update((view) => withLower(view, next));
  const setViewMode = (viewMode: WorkspaceViewMode) =>
    patch(viewMode === 'edit' ? { viewMode, showcaseClean: false } : { viewMode });
  return {
    setSelection(selection: EditorSelection) {
      update((view, mirror) => {
        const track =
          selection.kind === 'track'
            ? selectSession(mirror)?.arrangement.tracks.find(
                (item) => item.id === selection.trackId,
              )
            : undefined;
        return withWorkspace(
          view,
          track
            ? { selection, focusedTrackId: track.kind === 'instrument' ? track.id : null }
            : { selection },
        );
      });
    },
    focusTrack: (focusedTrackId: TrackId | null) => patch({ focusedTrackId }),
    setBrowserOpen: (browserOpen: boolean) => patch({ browserOpen }),
    toggleBrowser: () =>
      update((view) => withWorkspace(view, { browserOpen: !view.workspace.browserOpen })),
    setInspectorOpen: (inspectorOpen: boolean) => patch({ inspectorOpen }),
    toggleInspector: () =>
      update((view) => withWorkspace(view, { inspectorOpen: !view.workspace.inspectorOpen })),
    setViewMode,
    toggleViewMode: () =>
      update((view) =>
        withWorkspace(
          view,
          view.workspace.viewMode === 'edit'
            ? { viewMode: 'showcase' }
            : { viewMode: 'edit', showcaseClean: false },
        ),
      ),
    setShowcaseColorMode: (showcaseColorMode: ColorMode) => patch({ showcaseColorMode }),
    setShowcaseFrame: (showcaseFrame: ShowcaseFrame) => patch({ showcaseFrame }),
    setShowcaseThemeId(showcaseThemeId: string) {
      saveDevicePreference('riffra.showcaseTheme', showcaseThemeId);
      patch({ showcaseThemeId });
    },
    setShowcaseClean: (showcaseClean: boolean) => patch({ showcaseClean }),
    setComputerSpeakers(computerSpeakers: boolean) {
      saveDevicePreference('riffra.computerSpeakers', String(computerSpeakers));
      output?.setDeviceSilenced(!computerSpeakers);
      patch({ computerSpeakers });
    },
    openMidiEditor(id: ClipId) {
      update((view) =>
        withLower(withWorkspace(view, { selection: { kind: 'clips', clipIds: [id] } }), {
          activeMidiClipId: id,
          view: 'midiEditor',
          collapsed: false,
        }),
      );
    },
    keepMidiClipVisible: (id: ClipId) => lower({ activeMidiClipId: id, collapsed: false }),
    openDevices: () => lower({ view: 'devices', collapsed: false }),
    openHistory: () => lower({ view: 'history', collapsed: false }),
    toggleLowerView(panel: LowerPanelView) {
      update((view) => {
        const current = view.workspace.lower;
        return withLower(
          view,
          current.view === panel && !current.collapsed
            ? { view: 'closed', collapsed: false, maximized: false }
            : { view: panel, collapsed: false },
        );
      });
    },
    closeLower: () => lower({ view: 'closed', collapsed: false, maximized: false }),
    setLowerCollapsed: (collapsed: boolean) =>
      lower({ collapsed, ...(collapsed ? { maximized: false } : {}) }),
    setLowerMaximized: (maximized: boolean) => lower({ collapsed: false, maximized }),
    setLowerHeight: (height: number) => lower({ height }),
    openAutomation(target: AutomationTarget) {
      update((view, mirror) => {
        const session = selectSession(mirror);
        const owner = session ? automationOwner(session.arrangement, target) : null;
        if (!owner) return view;
        const { automation } = view.workspace;
        return withWorkspace(view, {
          automation:
            owner.kind === 'track'
              ? {
                  ...automation,
                  trackTargets: { ...automation.trackTargets, [owner.id]: target },
                }
              : { ...automation, mixerTarget: target },
        });
      });
    },
    toggleTrackAutomation(id: TrackId) {
      update((view) => {
        const { automation } = view.workspace;
        return withWorkspace(view, {
          automation: {
            ...automation,
            trackTargets: automation.trackTargets[id]
              ? withoutTrackTarget(automation.trackTargets, id)
              : {
                  ...automation.trackTargets,
                  [id]: { kind: 'trackMix', trackId: id, parameter: 'volume' },
                },
          },
        });
      });
    },
    closeTrackAutomation(id: TrackId) {
      update((view) => {
        const { automation } = view.workspace;
        return withWorkspace(view, {
          automation: {
            ...automation,
            trackTargets: withoutTrackTarget(automation.trackTargets, id),
          },
        });
      });
    },
    closeMixerAutomation() {
      update((view) =>
        withWorkspace(view, {
          automation: { ...view.workspace.automation, mixerTarget: null },
        }),
      );
    },
  };
}
