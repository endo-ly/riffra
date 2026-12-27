import { useEffect, useState } from 'react';
import { openScoreYaml } from '@/native/dialog';
import { notify } from '@/shared/notify';
import {
  selectCanonical,
  selectHostReady,
  useAtComputer,
  useMirror,
  useSessionActions,
} from '@/session';
import { ConfirmDialog } from '@/shared/ui/ConfirmDialog';
import { Notice } from '@/shared/ui/message/Notice';
import styles from './ScoreSyncNotice.module.css';

const MAX_DIAGNOSTICS = 5;

/** Notices for a linked Score whose file and Project have diverged. */
const DIVERGED_NOTICES = {
  unreflected: {
    tone: 'info',
    title: 'Changes not in score.yaml',
    message: 'Ask your agent to bring these changes into the Score.',
  },
  held: {
    tone: 'warning',
    title: 'score.yaml changed',
    message: 'Rebuilding waits until the Project changes are in the Score.',
  },
} as const;

export function ScoreSyncNotice() {
  const atComputer = useAtComputer();
  const scoreSync = useMirror((mirror) => mirror.scoreSync);
  const headFromScore = useMirror(
    (mirror) => selectCanonical(mirror)?.history.head.origin === 'scoreFile',
  );
  const projectSwitching = useMirror((mirror) => mirror.projectSwitching);
  const { project, workspace, history } = useSessionActions();
  const { rebuildScore, restoreScore } = project;
  const { openHistory } = workspace;
  const { selectUnreflected } = history;
  const hostConnected = useMirror(selectHostReady);
  const [working, setWorking] = useState(false);
  const [confirmingRebuild, setConfirmingRebuild] = useState(false);
  useEffect(() => {
    setConfirmingRebuild(false);
  }, [scoreSync?.state]);
  if (
    !scoreSync ||
    scoreSync.state === 'unlinked' ||
    scoreSync.state === 'synced' ||
    scoreSync.state === 'reading'
  )
    return null;

  const perform = async (operation: () => Promise<unknown>) => {
    setWorking(true);
    try {
      await operation();
    } finally {
      setWorking(false);
    }
  };
  const rebuild = (path?: string) => perform(() => rebuildScore(path ? { path } : undefined));
  const relink = async () => {
    const path = await openScoreYaml().catch((error: unknown) => {
      notify.error('Score could not be selected', { cause: error });
      return null;
    });
    if (path) await rebuild(path);
  };
  const disabled = !hostConnected || projectSwitching || working;

  if (scoreSync.state === 'failed') {
    const diagnostics = scoreSync.diagnostics ?? [];
    return (
      <Notice
        tone="danger"
        title="Score sync failed"
        message={`${scoreSync.path ? `${scoreSync.path} could not be applied. ` : ''}The Project keeps its last successful sync.`}
        actions={[
          { label: 'Retry', onClick: () => void rebuild(), disabled },
          ...(atComputer
            ? [{ label: 'Link another Score…', onClick: () => void relink(), disabled }]
            : []),
        ]}
        details={
          diagnostics.length > 0
            ? {
                summary: `${diagnostics.length} issue${diagnostics.length === 1 ? '' : 's'}`,
                content: (
                  <ul className={styles.diagnostics}>
                    {diagnostics.slice(0, MAX_DIAGNOSTICS).map((diagnostic, index) => (
                      <li key={`${diagnostic.path}-${index}`}>
                        <code>
                          {diagnostic.path || 'score'}
                          {diagnostic.line > 0 ? `:${diagnostic.line}:${diagnostic.column}` : ''}
                        </code>{' '}
                        {diagnostic.message}
                      </li>
                    ))}
                  </ul>
                ),
              }
            : undefined
        }
      />
    );
  }

  const diverged = DIVERGED_NOTICES[scoreSync.state];
  return (
    <>
      <Notice
        tone={diverged.tone}
        title={diverged.title}
        message={diverged.message}
        actions={[
          {
            label: 'Show changes',
            onClick: () => {
              openHistory();
              selectUnreflected();
            },
          },
          ...(scoreSync.state === 'unreflected' && headFromScore
            ? [
                {
                  label: 'Restore score.yaml',
                  onClick: () => void perform(restoreScore),
                  disabled,
                },
              ]
            : []),
          {
            label: 'Rebuild from score.yaml',
            onClick: () => setConfirmingRebuild(true),
            disabled,
          },
        ]}
      />
      {confirmingRebuild && (
        <ConfirmDialog
          title="Discard changes not in score.yaml?"
          message="They stay in the history and can be restored."
          confirmLabel="Rebuild"
          danger
          onConfirm={() => {
            setConfirmingRebuild(false);
            void rebuild();
          }}
          onCancel={() => setConfirmingRebuild(false)}
        />
      )}
    </>
  );
}
