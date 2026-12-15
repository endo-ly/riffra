interface OverlayEntry {
  close: () => void;
  closeDisabled: () => boolean;
}

const overlayStack: OverlayEntry[] = [];

function handleWindowKeyDown(event: KeyboardEvent) {
  if (event.key !== 'Escape' || event.defaultPrevented) return;
  const top = overlayStack.at(-1);
  if (!top || top.closeDisabled()) return;
  event.preventDefault();
  event.stopPropagation();
  top.close();
}

/** Registers an overlay on the shared stack and returns its remover. */
export function pushOverlay(entry: OverlayEntry): () => void {
  overlayStack.push(entry);
  if (overlayStack.length === 1) window.addEventListener('keydown', handleWindowKeyDown);
  return () => {
    const index = overlayStack.indexOf(entry);
    if (index !== -1) overlayStack.splice(index, 1);
    if (overlayStack.length === 0) window.removeEventListener('keydown', handleWindowKeyDown);
  };
}

/** Reports whether any modal or menu is currently open. */
export function hasOpenOverlay(): boolean {
  return overlayStack.length > 0;
}
