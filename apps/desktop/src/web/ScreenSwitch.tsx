import { lazy, Suspense, useLayoutEffect, useState } from 'react';
import {
  applyDeviceViewport,
  initialDeviceScreen,
  saveDeviceScreen,
  type DeviceScreen,
} from './device-screen';

const AppScreen = lazy(() => import('@/app/App'));
const MobileScreen = lazy(() => import('@/mobile/MobileShell'));

export function ScreenSwitch() {
  const [screen, setScreen] = useState<DeviceScreen>(initialDeviceScreen);
  useLayoutEffect(() => {
    applyDeviceViewport(screen);
  }, [screen]);

  const openMobileView = () => {
    saveDeviceScreen('mobile');
    setScreen('mobile');
  };
  const openDesktopView = () => {
    saveDeviceScreen('app');
    setScreen('app');
  };

  return (
    <Suspense fallback={null}>
      {screen === 'mobile' ? (
        <MobileScreen onOpenDesktopView={openDesktopView} />
      ) : (
        <AppScreen onOpenMobileView={openMobileView} />
      )}
    </Suspense>
  );
}
