import { sidechainTargetName } from '@/model/automation';
import type {
  Arrangement,
  ArrangementMutationResult,
  AutomationTarget,
  SidechainSend,
  Track,
} from '@/model/generated';
import {
  selectTrackColor,
  useMirror,
  useSessionApi,
  useSessionCommand,
  useSidechainSendControl,
} from '@/session';
import { SidechainSendControls } from '@/shared/ui/audio/SidechainSendControls';
import { notify } from '@/shared/notify';
import controls from '@/shared/ui/controls.module.css';
import { Dialog, DialogRow, DialogSection } from '@/shared/ui/Dialog';
import { ReturnSendControls } from './ReturnSendControls';

interface Props {
  sessionId: string;
  arrangement: Arrangement;
  track: Track;
  onClose: () => void;
  onOpenAutomation: (target: AutomationTarget) => void;
}

export function MixerRouting({ sessionId, arrangement, track, onClose, onOpenAutomation }: Props) {
  const api = useSessionApi();
  const sessionCommit = useSessionCommand();
  const color = useMirror((mirror) => selectTrackColor(mirror, track.id));
  const onError = (message: string) => notify.error('Routing failed', { cause: message });
  const commit = (operation: Promise<ArrangementMutationResult>) => {
    void sessionCommit(operation, { onError });
  };
  const returns = arrangement.mixer.buses.filter((bus) => bus.kind === 'return');
  const sends = arrangement.mixer.sends.filter((send) => send.trackId === track.id);
  const sidechainSends = arrangement.mixer.sidechainSends.filter(
    (send) => send.sourceTrackId === track.id,
  );
  const unusedReturns = returns.filter((bus) => !sends.some((send) => send.returnBusId === bus.id));
  return (
    <Dialog
      label={`${track.name} routing`}
      title={track.name}
      subtitle="Routing"
      icon="route"
      color={color}
      closeOnBackdrop
      onClose={onClose}
    >
      <DialogSection title="Output">
        <DialogRow label="Main output">
          <select
            className={controls.control}
            aria-label="Main output"
            value={track.outputBusId ?? ''}
            onChange={(e) => commit(api.setTrackOutput(track.id, e.currentTarget.value || null))}
          >
            <option value="">Master</option>
            {arrangement.mixer.buses
              .filter((bus) => bus.kind === 'group')
              .map((bus) => (
                <option key={bus.id} value={bus.id}>
                  {bus.name}
                </option>
              ))}
          </select>
        </DialogRow>
      </DialogSection>
      <DialogSection
        title="Sends"
        action={
          <select
            className={controls.actionSelect}
            aria-label="Add Send"
            value=""
            disabled={!unusedReturns.length}
            onChange={(e) => {
              if (e.currentTarget.value)
                commit(api.addSend(track.id, e.currentTarget.value, -6, 'postFader'));
            }}
          >
            <option value="">+ Add Send</option>
            {unusedReturns.map((bus) => (
              <option key={bus.id} value={bus.id}>
                {bus.name}
              </option>
            ))}
          </select>
        }
      >
        {sends.map((send) => {
          const returnName =
            returns.find((bus) => bus.id === send.returnBusId)?.name ?? 'Missing Return';
          const endpoint = (
            <select
              className={controls.control}
              aria-label="Return"
              value={send.returnBusId}
              onChange={(e) =>
                commit(api.updateSend(send.id, { returnBusId: e.currentTarget.value }))
              }
            >
              {returns
                .filter(
                  (bus) =>
                    bus.id === send.returnBusId ||
                    !sends.some((other) => other.returnBusId === bus.id),
                )
                .map((bus) => (
                  <option key={bus.id} value={bus.id}>
                    {bus.name}
                  </option>
                ))}
            </select>
          );
          return (
            <ReturnSendControls
              key={send.id}
              sessionId={sessionId}
              send={send}
              label={`${returnName} send`}
              endpoint={endpoint}
              commit={commit}
              onError={onError}
              onPositionChange={(position) => commit(api.updateSend(send.id, { position }))}
              onOpenAutomation={() => onOpenAutomation({ kind: 'sendLevel', sendId: send.id })}
              onRemove={() => commit(api.removeSend(send.id))}
            />
          );
        })}
        {!sends.length && (
          <p className={controls.placeholder}>
            {returns.length
              ? 'No Sends. Add one to feed a Return channel in parallel.'
              : 'Add a Return channel to create Sends.'}
          </p>
        )}
      </DialogSection>
      <DialogSection title="Sidechain">
        {sidechainSends.map((send) => (
          <TargetSidechain
            key={send.id}
            sessionId={sessionId}
            send={send}
            endpointName={sidechainTargetName(arrangement, send.targetDeviceId) ?? 'Unknown device'}
            commit={commit}
            onError={onError}
            onOpenAutomation={() =>
              onOpenAutomation({ kind: 'sidechainSendLevel', sidechainSendId: send.id })
            }
          />
        ))}
        {!sidechainSends.length && (
          <p className={controls.placeholder}>
            Add sidechain sends from the target device in Devices.
          </p>
        )}
      </DialogSection>
    </Dialog>
  );
}

function TargetSidechain({
  sessionId,
  send,
  endpointName,
  commit,
  onError,
  onOpenAutomation,
}: {
  sessionId: string;
  send: SidechainSend;
  endpointName: string;
  commit: (operation: Promise<ArrangementMutationResult>) => void;
  onError: (message: string) => void;
  onOpenAutomation: () => void;
}) {
  const control = useSidechainSendControl(send, { sessionId, commit, onError });
  return (
    <SidechainSendControls
      {...control}
      endpointName={endpointName}
      onOpenAutomation={onOpenAutomation}
    />
  );
}
