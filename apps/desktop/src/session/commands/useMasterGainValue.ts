import { useCallback } from 'react';
import type { ClientCanonicalState, CreativeSession } from '@/model/generated';
import { useSessionContext } from '../session-context';
import { usePreviewedValue } from './usePreviewedValue';

export function useMasterGainValue(
  session: CreativeSession,
  options: {
    disabled?: boolean;
    /** Sends Runtime previews while dragging; off for clients that only commit. */
    preview?: boolean;
    onError?: (message: string) => void;
  } = {},
) {
  const { api } = useSessionContext();
  const read = useCallback(
    (canonical: ClientCanonicalState) => canonical.session.settings.masterDb,
    [],
  );
  return usePreviewedValue({
    value: session.settings.masterDb,
    sessionId: session.sessionId,
    target: 'master:gainDb',
    read,
    submit: (value) => api.setMasterGainDb(value),
    preview: options.preview === false ? undefined : (value) => api.previewMasterGainDb(value),
    disabled: options.disabled,
    onError: options.onError,
  });
}
