import { useSessionCommand } from '@/session/hooks/useSessionCommand';
import type {
  ArrangementMutationResult,
  AutomationLane,
  EffectOwner,
  MixBus,
  MixBusKind,
} from '@/model/generated';
import { useSession, useSessionContext } from '@/session/session-context';
import { useShallow } from 'zustand/react/shallow';
import { selectMissingDeviceIds } from '@/session/selectors';
import { ownerSelection, selectionOwner } from '@/model/editor-selection';
import { Icon } from '@/shared/ui/Icon';
import controls from '@/shared/ui/controls.module.css';
import { useMemo, useState } from 'react';
import { MixdownDialog } from '@/features/render/MixdownDialog';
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

export function MixerPanel() {
  const { api } = useSessionContext();
  const sessionCommit = useSessionCommand();
  const session = useSession((state) => state.project.boot!.canonical.session);
  const work = useSession((state) => state.project.boot!.canonical.work);
  const workspaceSelection = useSession((state) => state.workspace.selection);
  const setSelection = useSession((state) => state.workspace.setSelection);
  const openDevices = useSession((state) => state.workspace.openDevices);
  const openAutomation = useSession((state) => state.workspace.openAutomation);
  const missingDeviceIds = useSession(useShallow(selectMissingDeviceIds));
  const selectedTrackId = workspaceSelection.kind === 'track' ? workspaceSelection.trackId : null;
  const selectedOwner = selectionOwner(workspaceSelection);
  const selectOwner = (owner: EffectOwner) => setSelection(ownerSelection(owner));
  const openOwnerDevices = (owner: EffectOwner) => {
    selectOwner(owner);
    openDevices();
  };
  const selectTrack = (trackId: string) => setSelection({ kind: 'track', trackId });
  const openTrackDevices = (trackId: string) => {
    selectTrack(trackId);
    openDevices();
  };
  const { arrangement } = session;
  const { trackLanes, busNames, sendCounts, automatedBusIds, busesByKind } = useMemo(() => {
    const trackLanes = new Map<string, { volume?: AutomationLane; pan?: AutomationLane }>();
    const automatedBusIds = new Set<string>();
    for (const lane of arrangement.automationLanes) {
      if (lane.target.kind === 'trackMix') {
        const lanes = trackLanes.get(lane.target.trackId) ?? {};
        lanes[lane.target.parameter] = lane;
        trackLanes.set(lane.target.trackId, lanes);
      } else if (lane.target.kind === 'busMix') {
        automatedBusIds.add(lane.target.busId);
      }
    }
    const sendCounts = new Map<string, number>();
    for (const send of arrangement.mixer.sends)
      sendCounts.set(send.trackId, (sendCounts.get(send.trackId) ?? 0) + 1);
    return {
      trackLanes,
      busNames: new Map(arrangement.mixer.buses.map((bus) => [bus.id, bus.name])),
      sendCounts,
      automatedBusIds,
      busesByKind: {
        group: arrangement.mixer.buses.filter((bus) => bus.kind === 'group'),
        return: arrangement.mixer.buses.filter((bus) => bus.kind === 'return'),
      },
    };
  }, [arrangement.automationLanes, arrangement.mixer.buses, arrangement.mixer.sends]);
  const [routingTrackId, setRoutingTrackId] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [mixdownOpen, setMixdownOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  const commitMutation = sessionCommit;
  const commit = (operation: Promise<ArrangementMutationResult>) => {
    setError(null);
    void commitMutation(operation, { onError: setError });
  };
  const addBus = async (kind: MixBusKind) => {
    if (busy) return;
    setBusy(true);
    setError(null);
    try {
      const name = nextBusName(arrangement.mixer.buses, kind);
      await commitMutation(api.addMixBus(name, kind), { onError: setError });
    } finally {
      setBusy(false);
    }
  };
  const routingTrack = arrangement.tracks.find((track) => track.id === routingTrackId);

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
                onSelect={() => selectTrack(track.id)}
                onOpenDevices={() => openTrackDevices(track.id)}
                onOpenAutomation={() =>
                  openAutomation({ kind: 'trackMix', trackId: track.id, parameter: 'volume' })
                }
                onOpenRouting={() => setRoutingTrackId(track.id)}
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
                  onSelect={() => selectOwner({ kind: 'bus', id: bus.id })}
                  onOpenDevices={() => openOwnerDevices({ kind: 'bus', id: bus.id })}
                  onOpenAutomation={() =>
                    openAutomation({ kind: 'busMix', busId: bus.id, parameter: 'gain' })
                  }
                  onRemove={() => commit(api.removeMixBus(bus.id))}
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
        onOpenMixdown={() => setMixdownOpen(true)}
        onOpenDevices={() => openOwnerDevices({ kind: 'master' })}
        onError={setError}
        missingDeviceIds={missingDeviceIds}
        session={session}
      />
      {error && <InlineMessage tone="danger">{error}</InlineMessage>}
      {mixdownOpen && (
        <MixdownDialog
          key={session.sessionId}
          session={session}
          work={work}
          onClose={() => setMixdownOpen(false)}
        />
      )}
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
