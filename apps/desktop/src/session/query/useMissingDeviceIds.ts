import { useShallow } from 'zustand/react/shallow';
import type { DeviceId } from '@/model/generated';
import { missingDeviceIds } from '../mirror/selectors';
import { useMirror } from '../session-context';
import { useSessionQuery } from './useSessionQuery';

/** Devices of the active Project that cannot play: missing or quarantined plug-ins. */
export function useMissingDeviceIds(): DeviceId[] {
  const { data } = useSessionQuery('missingDependencies');
  return useMirror(
    useShallow((mirror) =>
      missingDeviceIds(data ?? [], mirror.runtimeProjection.activeDiagnostics),
    ),
  );
}
