import { useEffect } from 'react';
import type { Dispatch, SetStateAction } from 'react';
import { isEditableTypingTarget, isInteractiveControlTarget, isPrimaryMod } from '@/shared/input';
import { hasOpenOverlay } from '@/shared/ui/overlayStack';
import { useSessionStore } from '@/session/session-context';
import { selectHostReady, selectWorkspaceWaiting } from '@/session/selectors';

export function useAppShortcuts(setCommandOpen: Dispatch<SetStateAction<boolean>>) {
  const store = useSessionStore();
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      const state = store.getState();
      const { project, audio } = state;
      const typing = isEditableTypingTarget(event.target);
      // The view only changes what is shown, so these work whatever the Host is doing,
      // and they follow the physical key so an active IME cannot hide them.
      const plainKey =
        !event.defaultPrevented &&
        !isPrimaryMod(event) &&
        !event.altKey &&
        !event.shiftKey &&
        !event.repeat &&
        !typing &&
        !hasOpenOverlay();
      if (plainKey && event.code === 'KeyV') {
        state.workspace.toggleViewMode();
        return;
      }
      if (plainKey && event.code === 'KeyH' && state.workspace.viewMode === 'showcase') {
        state.workspace.setShowcaseClean(!state.workspace.showcaseClean);
        return;
      }
      if (!selectHostReady(state)) return;
      if (isPrimaryMod(event) && event.shiftKey && event.key.toLowerCase() === 'm') {
        event.preventDefault();
        void audio.toggleMute();
        return;
      }
      if (isPrimaryMod(event) && event.key.toLowerCase() === 'k') {
        event.preventDefault();
        setCommandOpen((open) => !open);
        return;
      }
      if (selectWorkspaceWaiting(state)) return;
      if (isPrimaryMod(event) && !event.shiftKey && !typing && event.key.toLowerCase() === 'b') {
        event.preventDefault();
        state.workspace.toggleBrowser();
        return;
      }
      if (isPrimaryMod(event) && !event.shiftKey && !typing && event.key.toLowerCase() === 'i') {
        event.preventDefault();
        state.workspace.toggleInspector();
        return;
      }
      if (isPrimaryMod(event) && !typing && event.key.toLowerCase() === 'z') {
        event.preventDefault();
        void (event.shiftKey ? project.redo() : project.undo());
        return;
      }
      if (isPrimaryMod(event) && !typing && event.key.toLowerCase() === 'y') {
        event.preventDefault();
        void project.redo();
        return;
      }
      if (
        event.key === ' ' &&
        state.workspace.viewMode === 'showcase' &&
        !event.defaultPrevented &&
        !isPrimaryMod(event) &&
        !event.altKey &&
        !event.repeat &&
        !typing &&
        !hasOpenOverlay() &&
        !isInteractiveControlTarget(event.target)
      ) {
        event.preventDefault();
        void state.transport.togglePlayback();
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [store, setCommandOpen]);
}
