import { useEffect, type RefObject } from 'react';
import { useStableCallback } from '@/shared/hooks/useStableCallback';
import { momentumDistance, momentumEnded, type PinchPoint } from '../model/timeline-view';

const PAN_START_PX = 8;
/** A finger that rests this long before it is lifted has no speed left. */
const FLICK_WINDOW_MS = 80;
const MIN_FLICK_SPEED = 0.1;

interface Finger {
  x: number;
  y: number;
}

interface Sample extends Finger {
  at: number;
}

interface PanAndPinchHandlers {
  /** The view starts to be moved by the user. */
  onStart: () => void;
  /** Moves the view with the finger, in pixels since the last call. */
  onPan: (deltaX: number, deltaY: number) => void;
  /** Two fingers touched; positions are measured from the element's left edge. */
  onPinchStart: (from: PinchPoint) => void;
  onPinch: (to: PinchPoint) => void;
  /** The view has come to rest. */
  onRest: () => void;
}

/**
 * Moves a view with one finger, widens it with two, and lets a flick run out.
 * The element takes `touch-action: none`, so the browser never claims a finger
 * half way. A mouse keeps its wheel and does not drag.
 */
export function usePanAndPinch(ref: RefObject<HTMLElement | null>, handlers: PanAndPinchHandlers) {
  const onStart = useStableCallback(handlers.onStart);
  const onPan = useStableCallback(handlers.onPan);
  const onPinchStart = useStableCallback(handlers.onPinchStart);
  const onPinch = useStableCallback(handlers.onPinch);
  const onRest = useStableCallback(handlers.onRest);

  useEffect(() => {
    const element = ref.current;
    if (!element) return;
    const fingers = new Map<number, Finger>();
    let moving = false;
    /** Whether the fingers did more than press, so the control under them stays unpressed. */
    let moved = false;
    let pinching = false;
    let samples: Sample[] = [];
    let frame = 0;

    const pinchPoint = (): PinchPoint | null => {
      const [first, second] = [...fingers.values()];
      if (!first || !second) return null;
      return {
        centerX: (first.x + second.x) / 2 - element.getBoundingClientRect().left,
        distance: Math.hypot(first.x - second.x, first.y - second.y),
      };
    };
    const start = () => {
      if (!moving) onStart();
      moving = true;
      moved = true;
      for (const id of fingers.keys())
        if (!element.hasPointerCapture(id)) element.setPointerCapture(id);
    };
    const rest = () => {
      if (!moving) return;
      moving = false;
      onRest();
    };
    const flick = (velocityX: number, velocityY: number) => {
      const speed = Math.hypot(velocityX, velocityY);
      const startedAt = performance.now();
      let travelled = 0;
      const step = (now: number) => {
        const elapsed = Math.max(0, now - startedAt);
        const distance = momentumDistance(speed, elapsed);
        const delta = distance - travelled;
        travelled = distance;
        onPan((velocityX / speed) * delta, (velocityY / speed) * delta);
        if (momentumEnded(speed, elapsed)) {
          frame = 0;
          rest();
        } else frame = requestAnimationFrame(step);
      };
      frame = requestAnimationFrame(step);
    };

    const onPointerDown = (event: PointerEvent) => {
      if (event.pointerType === 'mouse') {
        moved = false;
        return;
      }
      if (fingers.size === 2) return;
      if (fingers.size === 0) {
        // Catching a running flick is not a press on what lies under the finger.
        moved = frame !== 0;
        cancelAnimationFrame(frame);
        frame = 0;
      }
      fingers.set(event.pointerId, { x: event.clientX, y: event.clientY });
      samples = [{ x: event.clientX, y: event.clientY, at: event.timeStamp }];
      const point = pinchPoint();
      if (!point) return;
      start();
      pinching = true;
      onPinchStart(point);
    };
    const onPointerMove = (event: PointerEvent) => {
      const finger = fingers.get(event.pointerId);
      if (!finger) return;
      const deltaX = event.clientX - finger.x;
      const deltaY = event.clientY - finger.y;
      if (!moving && !pinching && Math.hypot(deltaX, deltaY) < PAN_START_PX) return;
      const previousCenterY = [...fingers.values()].reduce((sum, { y }) => sum + y, 0);
      if (!moving) start();
      finger.x = event.clientX;
      finger.y = event.clientY;
      const point = pinchPoint();
      if (point) {
        const centerY = [...fingers.values()].reduce((sum, { y }) => sum + y, 0);
        onPinch(point);
        onPan(0, (centerY - previousCenterY) / 2);
        return;
      }
      samples = [
        ...samples.filter(({ at }) => event.timeStamp - at < FLICK_WINDOW_MS),
        { x: event.clientX, y: event.clientY, at: event.timeStamp },
      ];
      onPan(deltaX, deltaY);
    };
    const onPointerEnd = (event: PointerEvent) => {
      if (!fingers.delete(event.pointerId)) return;
      if (fingers.size > 0) {
        pinching = false;
        samples = [];
        return;
      }
      const recent = samples.filter(({ at }) => event.timeStamp - at < FLICK_WINDOW_MS);
      const [first] = recent;
      const last = recent.at(-1);
      const elapsed = first && last ? last.at - first.at : 0;
      if (moving && first && last && elapsed > 0 && event.type === 'pointerup') {
        const velocityX = (last.x - first.x) / elapsed;
        const velocityY = (last.y - first.y) / elapsed;
        if (Math.hypot(velocityX, velocityY) > MIN_FLICK_SPEED) return flick(velocityX, velocityY);
      }
      rest();
    };
    const onClick = (event: MouseEvent) => {
      if (!moved) return;
      moved = false;
      event.stopPropagation();
      event.preventDefault();
    };

    element.addEventListener('pointerdown', onPointerDown);
    element.addEventListener('pointermove', onPointerMove);
    element.addEventListener('pointerup', onPointerEnd);
    element.addEventListener('pointercancel', onPointerEnd);
    element.addEventListener('click', onClick, true);
    return () => {
      cancelAnimationFrame(frame);
      element.removeEventListener('pointerdown', onPointerDown);
      element.removeEventListener('pointermove', onPointerMove);
      element.removeEventListener('pointerup', onPointerEnd);
      element.removeEventListener('pointercancel', onPointerEnd);
      element.removeEventListener('click', onClick, true);
    };
  }, [onPan, onPinch, onPinchStart, onRest, onStart, ref]);
}
