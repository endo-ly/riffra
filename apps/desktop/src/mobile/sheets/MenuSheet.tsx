import { useActiveSession, useSessionActions, useView } from '@/session';
import { useEditable } from '../hooks/useEditable';
import { SheetRow } from '../ui/SheetRow';
import styles from './sheets.module.css';

interface MenuSheetProps {
  onOpenVisual: () => void;
  onOpenHistory: () => void;
  onOpenDesktopView?: () => void;
}

export function MenuSheet({ onOpenVisual, onOpenHistory, onOpenDesktopView }: MenuSheetProps) {
  const editable = useEditable();
  const showcase = useView((view) => view.workspace.viewMode === 'showcase');
  const computerSpeakers = useView((view) => view.workspace.computerSpeakers);
  const history = useActiveSession((active) => active.canonical.history);
  const { project, workspace } = useSessionActions();

  return (
    <div className={styles.menu}>
      {showcase && <SheetRow label="Visual" mark="opens" onClick={onOpenVisual} />}
      <div className={styles.pair}>
        <SheetRow
          label="Undo"
          disabled={!editable || !history.canUndo}
          onClick={() => void project.undo()}
        />
        <SheetRow
          label="Redo"
          disabled={!editable || !history.canRedo}
          onClick={() => void project.redo()}
        />
      </div>
      <SheetRow
        label="History"
        value={`#${history.head.number}`}
        mark="opens"
        onClick={onOpenHistory}
      />
      <SheetRow
        label="Computer speakers"
        checked={computerSpeakers}
        onClick={() => workspace.setComputerSpeakers(!computerSpeakers)}
      />
      {onOpenDesktopView && (
        <SheetRow label="Desktop view" mark="opens" onClick={onOpenDesktopView} />
      )}
    </div>
  );
}
