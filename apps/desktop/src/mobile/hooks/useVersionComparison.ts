import { useRef, useState } from 'react';
import type { TickRange } from '@/model/generated';
import { useActiveSession, useMirror, useSessionActions } from '@/session';

/** One change and the versions around it. */
interface ComparedChange {
  readonly key: string;
  readonly range: TickRange;
}

/** Loops one change and switches what is heard between the versions around it. */
export function useVersionComparison() {
  const head = useActiveSession((active) => active.canonical.history.head.number);
  const audition = useMirror((mirror) => mirror.audition);
  const { playRange, startAudition, stopAudition } = useSessionActions().history;
  /** The change whose range is looped. A new head moves the ranges, which ends the comparison. */
  const [looped, setLooped] = useState<{ key: string; head: number } | null>(null);
  const [requested, setRequested] = useState<number | null>(null);
  const request = useRef(0);
  const isLooped = (key: string) => looped?.key === key && looped.head === head;
  const heard = audition.state === 'idle' ? head : (audition.revision ?? null);

  const listen = async ({ key, range }: ComparedChange, revision: number) => {
    const current = ++request.current;
    setRequested(revision);
    if (!isLooped(key)) {
      setLooped({ key, head });
      await playRange(range);
      if (request.current !== current) return;
    }
    await (revision === head ? stopAudition() : startAudition(revision, range));
    if (request.current === current) setRequested(null);
  };

  return {
    listen,
    isChosen: (key: string, revision: number) => isLooped(key) && (requested ?? heard) === revision,
    isPreparing: (revision: number) =>
      audition.state === 'preparing' && audition.revision === revision,
  };
}
