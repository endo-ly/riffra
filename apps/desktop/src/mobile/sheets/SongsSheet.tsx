import { useEffect, useState } from 'react';
import { selectProjectState, useMirror, useSessionActions } from '@/session';
import { InlineMessage } from '@/shared/ui/message/InlineMessage';
import { useEditable } from '../hooks/useEditable';
import { SheetRow } from '../ui/SheetRow';
import styles from './sheets.module.css';

/** Chooses the song that is open, on this device and on the computer. */
export function SongsSheet({ onClose }: { onClose: () => void }) {
  const projectState = useMirror(selectProjectState);
  const projectError = useMirror((mirror) => mirror.projectError);
  const { refreshList, open } = useSessionActions().project;
  const editable = useEditable();
  const [opening, setOpening] = useState<string | null>(null);
  useEffect(() => {
    void refreshList();
  }, [refreshList]);

  const choose = async (projectId: string) => {
    setOpening(projectId);
    const opened = await open(projectId);
    setOpening(null);
    if (opened) onClose();
  };
  return (
    <>
      <p className={styles.note}>Opens on the computer too</p>
      {projectError && <InlineMessage tone="danger">{projectError}</InlineMessage>}
      {projectState?.projects.map(({ projectId, name }) => {
        const current = projectId === projectState.activeProjectId;
        return (
          <SheetRow
            key={projectId}
            label={name}
            busy={projectId === opening}
            mark={current ? 'current' : undefined}
            aria-current={current || undefined}
            disabled={!editable && projectId !== opening}
            onClick={() => (current ? onClose() : void choose(projectId))}
          />
        );
      })}
    </>
  );
}
