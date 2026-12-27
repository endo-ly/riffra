import { useEffect } from 'react';
import { useSessionActions } from '@/session';
import { isEditableTypingTarget } from '@/shared/input';

/**
 * Shortcuts that apply inside the Workspace: playback with Space, and the
 * computer keyboard toggle that reaches the focused Instrument Track, if live
 * input is available.
 */
export function useWorkspaceShortcuts(toggleComputerKeyboard: (() => void) | null) {
  const { togglePlayback } = useSessionActions().transport;
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.defaultPrevented) return;
      if (
        toggleComputerKeyboard &&
        (event.ctrlKey || event.metaKey) &&
        event.shiftKey &&
        event.key.toLowerCase() === 'k'
      ) {
        event.preventDefault();
        if (!event.repeat) toggleComputerKeyboard();
        return;
      }
      if (event.key === ' ' && !isEditableTypingTarget(event.target)) {
        event.preventDefault();
        void togglePlayback();
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [toggleComputerKeyboard, togglePlayback]);
}
