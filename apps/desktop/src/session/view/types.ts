import type { EditorSelection } from '@/model/editor-selection';
import type { AutomationTarget, ClipId, TrackId } from '@/model/generated';
import type { ColorMode } from '@riffra/visual-renderer';
import { readDevicePreference } from './device-preferences';

export type LowerPanelView = 'midiEditor' | 'devices' | 'mixer' | 'playSurface' | 'history';
export type WorkspaceLowerView = 'closed' | LowerPanelView;
export type WorkspaceViewMode = 'edit' | 'showcase';
/** The screen shape Showcase draws in: the work area, or a fixed video frame. */
export type ShowcaseFrame = 'free' | '16:9' | '9:16';

export interface LowerAreaState {
  readonly activeMidiClipId: ClipId | null;
  readonly view: WorkspaceLowerView;
  readonly collapsed: boolean;
  readonly maximized: boolean;
  readonly height: number;
}

export interface WorkspaceState {
  readonly selection: EditorSelection;
  readonly focusedTrackId: TrackId | null;
  readonly browserOpen: boolean;
  readonly inspectorOpen: boolean;
  readonly viewMode: WorkspaceViewMode;
  readonly showcaseColorMode: ColorMode;
  readonly showcaseFrame: ShowcaseFrame;
  readonly showcaseThemeId: string | null;
  readonly computerSpeakers: boolean;
  /** Hides everything but Showcase so the screen can be recorded. */
  readonly showcaseClean: boolean;
  readonly lower: LowerAreaState;
  readonly automation: {
    readonly trackTargets: Partial<Record<TrackId, AutomationTarget>>;
    readonly mixerTarget: AutomationTarget | null;
  };
}

export interface HistoryUiState {
  readonly expandedRuns: readonly string[];
  readonly selectedRowId: string | null;
  readonly selectedGroupIndex: number | null;
  readonly hasUnreadRevisions: boolean;
}

export interface ViewState {
  readonly workspace: WorkspaceState;
  readonly historyUi: HistoryUiState;
}

/** Editing state that belongs to the active Project; presentation preferences outlive it. */
export function initialProjectWorkspace() {
  return {
    selection: { kind: 'none' },
    focusedTrackId: null,
    browserOpen: false,
    inspectorOpen: false,
    lower: {
      activeMidiClipId: null,
      view: 'closed',
      collapsed: false,
      maximized: false,
      height: 360,
    },
    automation: { trackTargets: {}, mixerTarget: null },
  } satisfies Partial<WorkspaceState>;
}

export function initialHistoryUi(): HistoryUiState {
  return {
    expandedRuns: [],
    selectedRowId: null,
    selectedGroupIndex: null,
    hasUnreadRevisions: false,
  };
}

export function initialViewState(): ViewState {
  return {
    workspace: {
      ...initialProjectWorkspace(),
      viewMode: 'edit',
      showcaseColorMode: 'track',
      showcaseFrame: 'free',
      showcaseThemeId: readDevicePreference('riffra.showcaseTheme'),
      computerSpeakers: readDevicePreference('riffra.computerSpeakers') === 'true',
      showcaseClean: false,
    },
    historyUi: initialHistoryUi(),
  };
}

export const isHistoryOpen = ({ view, collapsed }: LowerAreaState) =>
  view === 'history' && !collapsed;
/** Whether the lower area shows a panel that draws the selected History change. */
export const showsChangeHighlight = ({ view, collapsed }: LowerAreaState) =>
  !collapsed && (view === 'history' || view === 'midiEditor');
/** Whether Showcase is shown with everything else hidden. */
export const selectShowcaseClean = ({ workspace }: ViewState) =>
  workspace.viewMode === 'showcase' && workspace.showcaseClean;
