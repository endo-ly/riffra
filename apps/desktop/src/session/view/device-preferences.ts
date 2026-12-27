type DevicePreferenceKey = 'riffra.computerSpeakers' | 'riffra.showcaseTheme' | 'riffra.screen';

/** A choice kept on the device that shows the screen, outside the Host and the Project. */
export function readDevicePreference(key: DevicePreferenceKey): string | null {
  return globalThis.localStorage?.getItem(key) ?? null;
}

export function saveDevicePreference(key: DevicePreferenceKey, value: string): void {
  globalThis.localStorage?.setItem(key, value);
}
