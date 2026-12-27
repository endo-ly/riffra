import { useCallback, useEffect, useMemo, useRef, useState } from 'react';

/**
 * Lets the rows of a list load one at a time, topmost visible first. The Host
 * answers edits and seeks between two reads instead of after all of them.
 */
export function useLoadInTurn(ids: readonly string[]) {
  const [visible, setVisible] = useState<ReadonlySet<string>>(() => new Set());
  const [loaded, setLoaded] = useState<ReadonlySet<string>>(() => new Set());
  const elements = useRef(new Map<Element, string>());
  const observer = useRef<IntersectionObserver | null>(null);

  useEffect(() => {
    const observed = elements.current;
    const created = new IntersectionObserver((entries) =>
      setVisible((current) => {
        const next = new Set(current);
        for (const { target, isIntersecting } of entries) {
          const id = observed.get(target);
          if (id === undefined) continue;
          if (isIntersecting) next.add(id);
          else next.delete(id);
        }
        return next;
      }),
    );
    observer.current = created;
    for (const element of observed.keys()) created.observe(element);
    return () => created.disconnect();
  }, []);

  /** Follows whether a row is on screen; returns the cleanup of its `ref`. */
  const track = useCallback((element: Element, id: string) => {
    elements.current.set(element, id);
    observer.current?.observe(element);
    return () => {
      elements.current.delete(element);
      observer.current?.unobserve(element);
    };
  }, []);
  const markLoaded = useCallback(
    (id: string) => setLoaded((current) => new Set(current).add(id)),
    [],
  );
  const turn = useMemo(
    () => ids.find((id) => visible.has(id) && !loaded.has(id)) ?? null,
    [ids, loaded, visible],
  );
  return { track, markLoaded, mayLoad: (id: string) => id === turn || loaded.has(id) };
}
