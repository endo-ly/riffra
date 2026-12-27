import { selectWorkspaceWaiting, useMirror } from '@/session';

/** Whether edits reach the Host now; false while it is away, opening a song or loading sounds. */
export function useEditable(): boolean {
  return !useMirror(selectWorkspaceWaiting);
}
