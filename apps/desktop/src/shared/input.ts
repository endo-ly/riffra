/** Keys whose activation adjusts a focused value control rather than committing on each step. */
export const ADJUSTMENT_KEYS = new Set([
  'ArrowLeft',
  'ArrowRight',
  'ArrowUp',
  'ArrowDown',
  'Home',
  'End',
  'PageUp',
  'PageDown',
]);

/** Returns whether the primary modifier (Control or Command) is held. */
export function isPrimaryMod(event: { ctrlKey: boolean; metaKey: boolean }): boolean {
  return event.ctrlKey || event.metaKey;
}

/** Returns whether a keyboard event originated in a control that owns text input. */
export function isEditableTypingTarget(target: EventTarget | null): boolean {
  const element = target as HTMLElement | null;
  return Boolean(
    element &&
    (element.tagName === 'INPUT' ||
      element.tagName === 'TEXTAREA' ||
      element.tagName === 'SELECT' ||
      element.isContentEditable ||
      (typeof element.closest === 'function' &&
        Boolean(element.closest('[contenteditable="true"]')))),
  );
}

/** Returns whether the focused control owns the key press through its native activation. */
export function isInteractiveControlTarget(target: EventTarget | null): boolean {
  const element = target as HTMLElement | null;
  return Boolean(
    element &&
    typeof element.closest === 'function' &&
    element.closest('button, a[href], input, select, textarea, [role="button"]'),
  );
}

/** Wheel delta the WebView reports for one mouse-wheel notch. */
const WHEEL_NOTCH_PIXELS = 100;

/**
 * Scrolls `element` by `pixelsPerNotch` per notch of a plain vertical wheel,
 * replacing the WebView's fixed distance. Modified and horizontal wheels stay
 * with the caller or the native scroll.
 */
export function scrollWheelVertically(
  element: HTMLElement,
  event: WheelEvent,
  pixelsPerNotch: number,
): void {
  if (event.ctrlKey || event.metaKey || event.altKey || event.shiftKey) return;
  if (Math.abs(event.deltaY) <= Math.abs(event.deltaX)) return;
  event.preventDefault();
  element.scrollTop += (event.deltaY / WHEEL_NOTCH_PIXELS) * pixelsPerNotch;
}
