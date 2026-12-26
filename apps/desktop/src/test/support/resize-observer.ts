import { vi } from 'vitest';

/** Stands in for the `ResizeObserver` jsdom lacks; the returned function reports a resize. */
export function stubResizeObserver(): () => void {
  const observers = new Set<() => void>();
  vi.stubGlobal(
    'ResizeObserver',
    class {
      private readonly notify: () => void;
      constructor(callback: () => void) {
        this.notify = callback;
      }
      observe() {
        observers.add(this.notify);
      }
      disconnect() {
        observers.delete(this.notify);
      }
    },
  );
  return () => observers.forEach((notify) => notify());
}
