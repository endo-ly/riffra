import { useMemo } from 'react';
import type { DeviceId } from '@/model/generated';
import { missingDeviceIds } from '../mirror/selectors';
import { useMirror } from '../session-context';
import { useSessionQuery } from './useSessionQuery';

/** Devices of the active Project that cannot play: missing or quarantined plug-ins. */
export function useMissingDeviceIds(): DeviceId[] {
  const { data } = useSessionQuery('missingDependencies');
  const diagnostics = useMirror((mirror) => mirror.runtimeProjection.activeDiagnostics);
  return useMemo(() => missingDeviceIds(data ?? [], diagnostics), [data, diagnostics]);
}
