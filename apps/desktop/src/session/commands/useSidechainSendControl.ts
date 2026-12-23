import { useCallback } from 'react';
import type {
  ArrangementMutationResult,
  ClientCanonicalState,
  SendPosition,
  SidechainSend,
} from '@/model/generated';
import { useSessionContext } from '../session-context';
import { usePreviewedValue } from './usePreviewedValue';

interface SidechainSendControlOptions {
  sessionId: string;
  commit: (operation: Promise<ArrangementMutationResult>) => void;
  onError?: (message: string) => void;
}

/** The level edit and the switches of one sidechain send. */
export function useSidechainSendControl(
  send: SidechainSend,
  { sessionId, commit, onError }: SidechainSendControlOptions,
) {
  const { api } = useSessionContext();
  const read = useCallback(
    (canonical: ClientCanonicalState) =>
      canonical.session.arrangement.mixer.sidechainSends.find((item) => item.id === send.id)
        ?.levelDb,
    [send.id],
  );
  const level = usePreviewedValue({
    value: send.levelDb,
    sessionId,
    target: `sidechainSend:${send.id}:levelDb`,
    read,
    submit: (levelDb) => api.updateSidechainSend(send.id, { levelDb }),
    preview: (levelDb) => api.previewSidechainSendLevel(send.id, levelDb),
    disabled: !send.enabled,
    onError,
  });
  return {
    level,
    position: send.position,
    enabled: send.enabled,
    onPositionChange: (position: SendPosition) =>
      commit(api.updateSidechainSend(send.id, { position })),
    onEnabledChange: (enabled: boolean) => commit(api.updateSidechainSend(send.id, { enabled })),
    onRemove: () => commit(api.removeSidechainSend(send.id)),
  };
}
