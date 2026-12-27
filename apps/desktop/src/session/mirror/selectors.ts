import type {
  MissingDependency,
  ProjectionDiagnostics,
  Track,
  TrackId,
  ClipId,
  DeviceId,
} from '@/model/generated';
import { asDeviceId } from '@/model/ids';
import { resolveTrackColor } from '@/model/track-color';
import { DEFAULT_BUS_WORK, DEFAULT_TRACK_WORK } from '@/model/work';
import type { HostMirrorState } from './types';

export const selectBoot = (state: HostMirrorState) =>
  state.bootstrap.kind === 'ready' ? state.bootstrap.boot : null;
export const selectCanonical = (state: HostMirrorState) => selectBoot(state)?.canonical ?? null;
export const selectSession = (state: HostMirrorState) => selectCanonical(state)?.session ?? null;
export const selectWork = (state: HostMirrorState) => selectCanonical(state)?.work ?? null;
export const selectTrackWork = (state: HostMirrorState, trackId: TrackId) =>
  selectWork(state)?.tracks[trackId] ?? DEFAULT_TRACK_WORK;
const selectAnyTrackSoloed = (state: HostMirrorState): boolean => {
  const session = selectSession(state);
  const work = selectWork(state);
  return (
    session?.arrangement.tracks.some((track) => work?.tracks[track.id]?.solo ?? false) ?? false
  );
};
export const selectTrackInaudible = (state: HostMirrorState, trackId: TrackId): boolean => {
  const work = selectTrackWork(state, trackId);
  return work.muted || (!work.solo && selectAnyTrackSoloed(state));
};
export const selectBusWork = (state: HostMirrorState, busId: string) =>
  selectWork(state)?.buses[busId] ?? DEFAULT_BUS_WORK;
/** Display color of a Track: its own color, otherwise the palette entry for its position. */
export const selectTrackColor = (state: HostMirrorState, trackId: TrackId) => {
  const canonical = selectCanonical(state);
  const index = canonical?.session.arrangement.tracks.findIndex((track) => track.id === trackId);
  return resolveTrackColor(canonical?.work.tracks[trackId]?.color, index ?? -1);
};
export const selectProjectState = (state: HostMirrorState) =>
  selectBoot(state)?.projectState ?? null;
export const selectActiveProjectId = (state: HostMirrorState) =>
  selectBoot(state)?.projectState.activeProjectId ?? null;
export const selectTrack = (state: HostMirrorState, id: TrackId | null) =>
  id === null ? null : (state.readModel?.tracksById.get(id) ?? null);
export const selectMidiClip = (state: HostMirrorState, id: ClipId | null) =>
  id === null ? null : (state.readModel?.midiClipsById.get(id) ?? null);
export const selectHostReady = (state: HostMirrorState) =>
  state.hostConnection.mode !== 'disconnected' && !state.hostReconnecting;
/**
 * Whether a connection attempt is running: the user's, or the one Desktop
 * startup makes, whose outcome is the first numbered generation.
 */
export const selectHostConnecting = (state: HostMirrorState) =>
  state.hostReconnecting ||
  (state.hostConnection.mode === 'disconnected' && state.hostConnection.generation === 0);
/**
 * Whether editing waits: Riffra is restarting to install an update, the Host
 * is not ready, a Project is opening, or the Runtime is loading devices. Edits
 * made meanwhile would be lost or would restart the load, so the Workspace
 * Wait pauses the work area.
 */
export const selectWorkspaceWaiting = (state: HostMirrorState) =>
  state.appUpdate.installing ||
  !selectHostReady(state) ||
  state.projectSwitching ||
  state.runtimeProjection.loadProgress != null;
export const selectStartupRestoreReady = (state: HostMirrorState) => {
  const boot = selectBoot(state);
  return (
    selectHostReady(state) &&
    !!boot?.nativeAvailable &&
    !boot.safeMode &&
    state.runtimeStartupFinished &&
    state.foregroundJobId === null
  );
};
export const selectPlaybackOutOfSync = (state: HostMirrorState) =>
  state.runtimeProjection.state === 'failed' &&
  state.runtimeProjection.lastErrorCode !== 'timelineBusy';
export const selectRuntimeReady = (state: HostMirrorState) =>
  !selectPlaybackOutOfSync(state) &&
  !['starting', 'faulted', 'offline'].includes(state.audioStatus.state);
/** Position for views animated from the playhead ref while playback is running. */
export const selectStoppedPlayheadTick = (state: HostMirrorState): number | null =>
  state.transportStatus?.state === 'playing' ? null : state.transportDisplayTick;

/** Devices that cannot play: missing or quarantined plug-ins. */
export function missingDeviceIds(
  missing: readonly MissingDependency[],
  diagnostics: ProjectionDiagnostics | null | undefined,
): DeviceId[] {
  return [
    ...new Set([
      ...missing.filter((item) => item.kind === 'plugin').map((item) => asDeviceId(item.id)),
      ...(diagnostics?.missingDeviceIds ?? []),
      ...(diagnostics?.quarantinedDeviceIds ?? []),
    ]),
  ];
}

export function isTrackInstrumentPlayable(
  track: Track | null,
  unavailableDeviceIds: readonly DeviceId[],
): boolean {
  if (track?.kind !== 'instrument' || !track.instrument) return false;
  const { id, source } = track.instrument;
  return !(
    source.type === 'vst3' &&
    (source.disabledPlaceholder || unavailableDeviceIds.includes(id))
  );
}
