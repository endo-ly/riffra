import type { EffectOwner, MixBus, MixBusKind, TrackId } from '@/model/generated';
import {
  useActiveSession,
  useMissingDeviceIds,
  useSessionActions,
  useSessionApi,
  useSessionCommand,
  useView,
} from '@/session';
import { ownerSelection, selectionOwner } from '@/model/editor-selection';
import { Icon } from '@/shared/ui/Icon';
import controls from '@/shared/ui/controls.module.css';
import { useCallback, useMemo, useState } from 'react';
import { indexMixer } from './model/mixer-index';
import styles from './Mixer.module.css';
import { MixerBusChannelStrip } from './MixerBusChannelStrip';
import { MixerMasterChannelStrip } from './MixerMasterChannelStrip';
import { MixerRouting } from './MixerRouting';
import { MixerTrackChannelStrip } from './MixerTrackChannelStrip';
import { InlineMessage } from '@/shared/ui/message/InlineMessage';

function nextBusName(buses: readonly MixBus[], kind: MixBusKind) {
  const prefix = kind === 'group' ? 'Group' : 'Return';
  const existing = new Set(buses.map((bus) => bus.name));
  let index = 1;
  while (existing.has(`${prefix} ${index}`)) index += 1;
  return `${prefix} ${index}`;
}

export function MixerPanel({ onOpenMixdown }: { onOpenMixdown: () => void }) {
  const api = useSessionApi();
  const sessionCommit = useSessionCommand();
  const { session, readModel } = useActiveSession();
  const workspaceSelection = useView((view) => view.workspace.selection);
  const { setSelection, openDevices, openAutomation } = useSessionActions().workspace;
  const missingDeviceIds = useMissingDeviceIds();
  const selectedTrackId = workspaceSelection.kind === 'track' ? workspaceSelection.trackId : null;
  const selectedOwner = selectionOwner(workspaceSelection);
  const openOwnerDevices = useCallback(
    (owner: EffectOwner) => {
      setSelection(ownerSelection(owner));
      openDevices();
    },
    [openDevices, setSelection],
  );
  const selectTrack = useCallback(
    (trackId: TrackId) => setSelection({ kind: 'track', trackId }),
    [setSelection],
  );
  const openTrackDevices = useCallback(
    (trackId: TrackId) => openOwnerDevices({ kind: 'track', id: trackId }),
    [openOwnerDevices],
  );
  const openTrackAutomation = useCallback(
    (trackId: TrackId) => openAutomation({ kind: 'trackMix', trackId, parameter: 'volume' }),
    [openAutomation],
  );
  const selectBus = useCallback(
    (busId: string) => setSelection({ kind: 'bus', busId }),
    [setSelection],
  );
  const openBusDevices = useCallback(
    (busId: string) => openOwnerDevices({ kind: 'bus', id: busId }),
    [openOwnerDevices],
  );
  const openBusAutomation = useCallback(
    (busId: string) => openAutomation({ kind: 'busMix', busId, parameter: 'gain' }),
    [openAutomation],
  );
  const { arrangement } = session;
  const { tracksById } = readModel;
  const { trackLanes, busNames, sendCounts, automatedBusIds, busesByKind } = useMemo(
    () => indexMixer(arrangement.automationLanes, arrangement.mixer.buses, arrangement.mixer.sends),
    [arrangement.automationLanes, arrangement.mixer.buses, arrangement.mixer.sends],
  );
  const [routingTrackId, setRoutingTrackId] = useState<TrackId | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const removeBus = useCallback(
    (busId: string) => {
      setError(null);
      void sessionCommit(api.removeMixBus(busId), { onError: setError });
    },
    [api, sessionCommit],
  );
  const addBus = async (kind: MixBusKind) => {
    if (busy) return;
    setBusy(true);
    setError(null);
    try {
      const name = nextBusName(arrangement.mixer.buses, kind);
      await sessionCommit(api.addMixBus(name, kind), { onError: setError });
    } finally {
      setBusy(false);
    }
  };
  const routingTrack = routingTrackId ? tracksById.get(routingTrackId) : undefined;

  return (
    <div className={styles.panel} aria-label="Mixer" data-mixer-panel>
      <div className={styles.trackViewport}>
        {arrangement.tracks.length || arrangement.mixer.buses.length ? (
          <div className={styles.trackRail}>
            {arrangement.tracks.map((track, trackIndex) => (
              <MixerTrackChannelStrip
                key={track.id}
                sessionId={session.sessionId}
                track={track}
                trackIndex={trackIndex}
                volumeAutomation={trackLanes.get(track.id)?.volume}
                panAutomation={trackLanes.get(track.id)?.pan}
                selected={selectedTrackId === track.id}
                missingDeviceIds={missingDeviceIds}
                onSelect={selectTrack}
                onOpenDevices={openTrackDevices}
                onOpenAutomation={openTrackAutomation}
                onOpenRouting={setRoutingTrackId}
                outputName={(track.outputBusId && busNames.get(track.outputBusId)) ?? 'Master'}
                sendCount={sendCounts.get(track.id) ?? 0}
                onError={setError}
              />
            ))}
            {(['group', 'return'] as const).flatMap((kind) =>
              busesByKind[kind].map((bus) => (
                <MixerBusChannelStrip
                  key={bus.id}
                  sessionId={session.sessionId}
                  bus={bus}
                  selected={selectedOwner?.kind === 'bus' && selectedOwner.id === bus.id}
                  missingDeviceIds={missingDeviceIds}
                  onSelect={selectBus}
                  onOpenDevices={openBusDevices}
                  onOpenAutomation={openBusAutomation}
                  onRemove={removeBus}
                  automated={automatedBusIds.has(bus.id)}
                  onError={setError}
                />
              )),
            )}
            <div className={styles.addBusColumn}>
              <button
                type="button"
                className={controls.smallButton}
                disabled={busy}
                onClick={() => void addBus('group')}
              >
                <Icon name="plus" /> Group
              </button>
              <button
                type="button"
                className={controls.smallButton}
                disabled={busy}
                onClick={() => void addBus('return')}
              >
                <Icon name="plus" /> Return
              </button>
            </div>
          </div>
        ) : (
          <div className={styles.empty}>
            <strong>No tracks</strong>
            <span>Add tracks from the Timeline to start mixing.</span>
          </div>
        )}
      </div>

      <MixerMasterChannelStrip
        onOpenAutomation={() => openAutomation({ kind: 'masterGain' })}
        onOpenMixdown={onOpenMixdown}
        onOpenDevices={() => openOwnerDevices({ kind: 'master' })}
        onError={setError}
        missingDeviceIds={missingDeviceIds}
        session={session}
      />
      {error && <InlineMessage tone="danger">{error}</InlineMessage>}
      {routingTrack && (
        <MixerRouting
          sessionId={session.sessionId}
          onOpenAutomation={openAutomation}
          arrangement={arrangement}
          track={routingTrack}
          onClose={() => setRoutingTrackId(null)}
        />
      )}
    </div>
  );
}
