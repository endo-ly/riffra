import type { ArrangementMutationResult, ClientCanonicalState } from '@/model/generated';
import { HostConnectionChangedError } from '@/native/invoke';
import { errorText } from '@/shared/errors';
import { notify } from '@/shared/notify';
import { canonicalAcceptance, type CanonicalAcceptance } from '../mirror/reducer';
import type { SessionStore } from '../store';

type SessionMutation = Pick<ArrangementMutationResult, 'canonical' | 'projection'>;
type ApplyCanonicalState = (canonical: ClientCanonicalState) => CanonicalAcceptance;

function applyMutation(
  result: SessionMutation,
  applyCanonicalState: ApplyCanonicalState,
  onError: (message: string) => void,
): boolean {
  if (applyCanonicalState(result.canonical) === 'rejected') return false;
  if (result.projection.state === 'failed') onError(result.projection.message);
  return true;
}

export type SessionCommit = <T extends SessionMutation>(
  operation: Promise<T>,
  options?: { onError?: (message: string) => void },
) => Promise<T | null>;

export function createSessionCommit(applyCanonicalState: ApplyCanonicalState): SessionCommit {
  return async (operation, options) => {
    const onError =
      options?.onError ??
      ((message: string) => notify.error('Edit could not be applied', { cause: message }));
    let result;
    try {
      result = await operation;
    } catch (error) {
      if (!(error instanceof HostConnectionChangedError)) onError(errorText(error));
      return null;
    }
    return applyMutation(result, applyCanonicalState, onError) ? result : null;
  };
}

/** Applies the canonical state a command returned, which its event may not have delivered yet. */
export function canonicalApplier(store: SessionStore): ApplyCanonicalState {
  return (canonical) => {
    const acceptance = canonicalAcceptance(store.getState().mirror, canonical);
    if (acceptance === 'applied') store.dispatchHostEvent({ type: 'canonicalChanged', canonical });
    return acceptance;
  };
}
