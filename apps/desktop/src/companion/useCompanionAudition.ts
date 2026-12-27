import { useCallback, useEffect, useState, useSyncExternalStore } from 'react';
import {
  selectCanonical,
  selectHostReady,
  selectProjectState,
  selectSession,
  useMirror,
  useSessionActions,
} from '@/session';
import type { AuditionPlayerSnapshot, AuditionSlot } from './audition-player';
import type { AuditionVersion } from './model/audition';
import { AuditionDeck, type AuditionDeckSnapshot } from './audition-deck';

const EMPTY_PLAYER: AuditionPlayerSnapshot = {
  active: 'a',
  url: null,
  playing: false,
  position: 0,
  duration: 0,
};

const EMPTY_SNAPSHOT: AuditionDeckSnapshot = {
  versionA: 'head',
  versionB: null,
  activeSlot: 'a',
  rendering: false,
  updateAvailable: false,
  head: null,
  player: EMPTY_PLAYER,
};

export function useCompanionAudition() {
  const { auditionFiles } = useSessionActions();
  const canonical = useMirror(selectCanonical);
  const session = useMirror(selectSession);
  const projectState = useMirror(selectProjectState);
  const connected = useMirror(selectHostReady);
  const projectId = canonical?.projectId ?? null;
  const head = canonical?.history.head.number ?? null;
  const sequence = canonical?.sequence ?? 0;
  const projectName =
    session?.projectName?.trim() ||
    projectState?.projects.find((project) => project.projectId === projectId)?.name ||
    'Untitled Project';

  const [deck, setDeck] = useState<AuditionDeck | null>(null);

  useEffect(() => {
    const next = new AuditionDeck({
      renderAudition: (revision, signal) => auditionFiles.render(revision, signal),
    });
    setDeck(next);
    return () => next.destroy();
  }, [auditionFiles]);

  useEffect(() => {
    deck?.setHost({ projectId, head, sequence, connected, projectName });
  }, [deck, projectId, head, sequence, connected, projectName]);

  const subscribe = useCallback(
    (listener: () => void) => (deck ? deck.subscribe(listener) : () => undefined),
    [deck],
  );
  const getSnapshot = useCallback(() => (deck ? deck.getSnapshot() : EMPTY_SNAPSHOT), [deck]);
  const snapshot = useSyncExternalStore(subscribe, getSnapshot, getSnapshot);

  return {
    snapshot: snapshot.player,
    versionA: snapshot.versionA,
    versionB: snapshot.versionB,
    activeSlot: snapshot.activeSlot,
    updateAvailable: snapshot.updateAvailable,
    head: snapshot.head,
    rendering: snapshot.rendering,
    connected,
    selectVersion: (slot: AuditionSlot, revision: AuditionVersion | null) =>
      deck?.selectVersion(slot, revision),
    selectSlot: (slot: AuditionSlot) => deck?.selectSlot(slot),
    compare: (a: AuditionVersion, b: AuditionVersion) => deck?.compare(a, b),
    togglePlayback: () => deck?.togglePlayback(),
    updateAudition: () => deck?.updateAudition(),
    cancelRender: () => deck?.cancelRender(),
    seek: (seconds: number) => deck?.seek(seconds),
  };
}

export type CompanionAudition = ReturnType<typeof useCompanionAudition>;
