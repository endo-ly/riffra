import { useSyncExternalStore } from 'react';

const query = () => window.matchMedia('(orientation: landscape)');

function subscribe(listener: () => void) {
  const orientation = query();
  orientation.addEventListener('change', listener);
  return () => orientation.removeEventListener('change', listener);
}

/** Whether the phone lies on its side. */
export function useLandscape(): boolean {
  return useSyncExternalStore(subscribe, () => query().matches);
}
