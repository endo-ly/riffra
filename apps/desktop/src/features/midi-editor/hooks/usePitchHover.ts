import { useCallback, useRef } from 'react';

/**
 * Marks the pitch row and the piano key of the pitch under the pointer through
 * their attributes.
 */
export function usePitchHover() {
  const rollRef = useRef<HTMLDivElement>(null);
  const pitchRef = useRef<number | null>(null);
  const hoveredRef = useRef<HTMLElement[]>([]);

  const setHoverPitch = useCallback((pitch: number | null) => {
    if (pitchRef.current === pitch) return;
    pitchRef.current = pitch;
    for (const element of hoveredRef.current) element.removeAttribute('data-hover');
    hoveredRef.current = [];
    const roll = rollRef.current;
    if (!roll || pitch === null) return;
    const hovered = Array.from(roll.querySelectorAll<HTMLElement>(`[data-pitch="${pitch}"]`));
    for (const element of hovered) element.setAttribute('data-hover', '');
    hoveredRef.current = hovered;
  }, []);

  return { rollRef, setHoverPitch };
}
