import { useEffect, useRef, useState } from 'react';
import { pushOverlay } from './overlayStack';

/**
 * Keeps a modal surface on the shared overlay stack while it is mounted, and
 * returns the focus to where it was once the surface is gone.
 */
export function useModalOverlay(onClose: () => void, closeDisabled = false): void {
  const latest = useRef({ onClose, closeDisabled });
  const [returnFocus] = useState(() =>
    document.activeElement instanceof HTMLElement ? document.activeElement : null,
  );
  latest.current = { onClose, closeDisabled };

  useEffect(() => {
    const removeOverlay = pushOverlay({
      close: () => latest.current.onClose(),
      closeDisabled: () => latest.current.closeDisabled,
    });
    return () => {
      removeOverlay();
      returnFocus?.focus();
    };
  }, [returnFocus]);
}
