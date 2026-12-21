import { resolveTrackColor } from '@/model/track-color';
import { DEFAULT_BUS_WORK, DEFAULT_TRACK_WORK } from '@/model/work';
import type { SessionState } from './store';

export const selectSession = (state: SessionState) => state.project.boot?.canonical.session ?? null;
export const selectWork = (state: SessionState) => state.project.boot?.canonical.work ?? null;
export const selectTrackWork = (state: SessionState, trackId: string) =>
  state.project.boot?.canonical.work.tracks[trackId] ?? DEFAULT_TRACK_WORK;
export const selectBusWork = (state: SessionState, busId: string) =>
  state.project.boot?.canonical.work.buses[busId] ?? DEFAULT_BUS_WORK;
/** Display color of a Track: its own color, otherwise the palette entry for its position. */
export const selectTrackColor = (state: SessionState, trackId: string) => {
  const canonical = state.project.boot?.canonical;
  const index = canonical?.session.arrangement.tracks.findIndex((track) => track.id === trackId);
  return resolveTrackColor(canonical?.work.tracks[trackId]?.color, index ?? -1);
};
export const selectProjectState = (state: SessionState) => state.project.boot?.projectState ?? null;
export const selectActiveProjectId = (state: SessionState) =>
  state.project.boot?.projectState.activeProjectId ?? null;
export const selectTrack = (state: SessionState, id: string | null) =>
  id === null ? null : (state.readModel?.tracksById.get(id) ?? null);
export const selectMidiClip = (state: SessionState, id: string | null) =>
  id === null ? null : (state.readModel?.midiClipsById.get(id) ?? null);
/** Whether Showcase is shown with everything else hidden. */
export const selectShowcaseClean = (state: SessionState) =>
  state.workspace.viewMode === 'showcase' && state.workspace.showcaseClean;
export const selectHostReady = (state: SessionState) =>
  state.host.connection.mode !== 'disconnected' && !state.host.reconnecting;
/**
 * Whether a connection attempt is running: the user's, or the one Desktop
 * startup makes, whose outcome is the first numbered generation.
 */
export const selectHostConnecting = (state: SessionState) =>
  state.host.reconnecting ||
  (state.host.connection.mode === 'disconnected' && state.host.connection.generation === 0);
/**
 * Whether editing waits: Riffra is restarting to install an update, the Host
 * is not ready, a Project is opening, or the Runtime is loading devices. Edits
 * made meanwhile would be lost or would restart the load, so the Workspace
 * Wait pauses the work area.
 */
export const selectWorkspaceWaiting = (state: SessionState) =>
  state.appUpdate.installing ||
  !selectHostReady(state) ||
  state.project.switching ||
  state.runtime.projection.loadProgress != null;
export const selectStartupRestoreReady = (state: SessionState) =>
  selectHostReady(state) &&
  !!state.project.boot?.nativeAvailable &&
  !state.project.boot.safeMode &&
  state.runtime.startupFinished &&
  !state.jobs.active &&
  !state.jobs.activeJobId.current;
export const selectPlaybackOutOfSync = (state: SessionState) =>
  state.runtime.projection.state === 'failed' &&
  state.runtime.projection.lastErrorCode !== 'timelineBusy';
export const selectRuntimeReady = (state: SessionState) =>
  !selectPlaybackOutOfSync(state) &&
  !['starting', 'faulted', 'offline'].includes(state.audio.status.state);
export const selectMissingDeviceIds = (state: SessionState) => [
  ...new Set([
    ...state.missing.items.filter((item) => item.kind === 'plugin').map((item) => item.id),
    ...(state.runtime.projection.activeDiagnostics?.missingDeviceIds ?? []),
    ...(state.runtime.projection.activeDiagnostics?.quarantinedDeviceIds ?? []),
  ]),
];
export const selectTrackInstrumentPlayable = (state: SessionState, trackId: string | null) => {
  const track = selectTrack(state, trackId);
  if (track?.kind !== 'instrument' || !track.instrument) return false;
  const source = track.instrument.source;
  return !(
    source.type === 'vst3' &&
    (source.disabledPlaceholder || selectMissingDeviceIds(state).includes(track.instrument.id))
  );
};

/** Position for views animated from the playhead ref while playback is running. */
export const selectStoppedPlayheadTick = (state: SessionState): number | null =>
  state.transport.status?.state === 'playing' ? null : state.transport.displayTick;
