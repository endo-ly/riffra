import { readDevicePreference, saveDevicePreference } from '@/session';

export type DeviceScreen = 'app' | 'mobile';

const SMALL_SCREEN_BREAKPOINT = 600;

export function initialDeviceScreen(): DeviceScreen {
  const saved = readDevicePreference('riffra.screen');
  if (saved === 'app' || saved === 'mobile') return saved;
  return Math.min(screen.width, screen.height) < SMALL_SCREEN_BREAKPOINT ? 'mobile' : 'app';
}

export function saveDeviceScreen(value: DeviceScreen): void {
  saveDevicePreference('riffra.screen', value);
}

export function applyDeviceViewport(value: DeviceScreen): void {
  const viewport = document.querySelector('meta[name="viewport"]');
  if (!viewport) return;
  viewport.setAttribute(
    'content',
    value === 'app'
      ? 'width=1100, viewport-fit=cover'
      : 'width=device-width, initial-scale=1.0, viewport-fit=cover',
  );
}
