import clsx from 'clsx';
import { useEffect, useState } from 'react';
import {
  ActiveSessionBoundary,
  selectHostConnecting,
  selectHostReady,
  selectShowcaseClean,
  useActiveSession,
  useAtComputer,
  useMirror,
  useSessionActions,
  useSessionCommand,
  useView,
  useWorkstationStartup,
} from '@/session';
import { useAppShortcuts } from '@/app/hooks/useAppShortcuts';
import { usePlaceBrowserItem } from '@/features/timeline/hooks/usePlaceBrowserItem';
import { EditorWorkspace } from '@/app/workspace/EditorWorkspace';
import { PropertiesPanel } from '@/features/inspector/PropertiesPanel';
import { BrowserPanel } from '@/features/library/BrowserPanel';
import { AudioSettingsDialog } from '@/features/audio/AudioSettingsDialog';
import { MixdownDialog } from '@/features/render/MixdownDialog';
import { ToastStack } from '@/shared/ui/message/ToastStack';
import { BootScreen } from '@/app/layout/BootScreen';
import { GlobalControlBar } from '@/app/layout/GlobalControlBar';
import { ProjectHostSelector } from '@/features/project/ProjectHostSelector';
import { ProjectBoundRegion } from '@/app/layout/ProjectBoundRegion';
import { NoticeBar } from '@/app/status/NoticeBar';
import { WorkspaceWait } from '@/app/status/WorkspaceWait';
import { AppBodyLayout } from '@/app/layout/AppBodyLayout';
import { CommandPalette } from '@/app/layout/CommandPalette';
import { ShowcaseWorkspace } from '@/features/showcase/ShowcaseWorkspace';
import shellStyles from './AppShell.module.css';

export function AppShell({ onOpenMobileView }: { onOpenMobileView?: () => void }) {
  useWorkstationStartup();
  const [audioSettingsOpen, setAudioSettingsOpen] = useState(false);
  const [commandOpen, setCommandOpen] = useState(false);
  const [mixdownSessionId, setMixdownSessionId] = useState<string | null>(null);
  useAppShortcuts(setCommandOpen);
  const hostConnected = useMirror(selectHostReady);
  const { checkOnStartup } = useSessionActions().appUpdate;

  useEffect(() => {
    void checkOnStartup();
  }, [checkOnStartup]);

  useEffect(() => {
    if (!hostConnected) {
      setAudioSettingsOpen(false);
      setCommandOpen(false);
      setMixdownSessionId(null);
    }
  }, [hostConnected]);

  return (
    <ActiveSessionBoundary fallback={<HostBootScreen />}>
      <SessionShell
        audioSettingsOpen={audioSettingsOpen}
        onAudioSettingsOpenChange={setAudioSettingsOpen}
        commandOpen={commandOpen}
        onCommandOpenChange={setCommandOpen}
        mixdownSessionId={mixdownSessionId}
        onMixdownSessionIdChange={setMixdownSessionId}
        onOpenMobileView={onOpenMobileView}
      />
    </ActiveSessionBoundary>
  );
}

function HostBootScreen() {
  const connected = useMirror(selectHostReady);
  const connecting = useMirror(selectHostConnecting);
  const reason = useMirror((mirror) => mirror.hostConnection.reason);
  const bootstrap = useMirror((mirror) => mirror.bootstrap);
  const { project, host } = useSessionActions();
  return (
    <BootScreen
      selector={<ProjectHostSelector />}
      connected={connected}
      connecting={connecting}
      reason={reason}
      error={bootstrap.kind === 'error' ? bootstrap.message : null}
      loading={bootstrap.kind === 'loading'}
      onRetry={project.bootstrap}
      onReconnect={host.reconnect}
    />
  );
}

interface SessionShellProps {
  audioSettingsOpen: boolean;
  onAudioSettingsOpenChange: (open: boolean) => void;
  commandOpen: boolean;
  onCommandOpenChange: (open: boolean) => void;
  mixdownSessionId: string | null;
  onMixdownSessionIdChange: (sessionId: string | null) => void;
  onOpenMobileView?: () => void;
}

function SessionShell({
  audioSettingsOpen,
  onAudioSettingsOpenChange,
  commandOpen,
  onCommandOpenChange,
  mixdownSessionId,
  onMixdownSessionIdChange,
  onOpenMobileView,
}: SessionShellProps) {
  const session = useActiveSession((active) => active.session);
  const work = useActiveSession((active) => active.canonical.work);
  const atComputer = useAtComputer();
  const hostConnected = useMirror(selectHostReady);
  const viewMode = useView((view) => view.workspace.viewMode);
  const clean = useView(selectShowcaseClean);
  const { project, workspace, appUpdate } = useSessionActions();
  const { placeAtPlayhead } = usePlaceBrowserItem(useSessionCommand());

  const commandItems = [
    {
      section: 'VIEW',
      label: viewMode === 'showcase' ? 'Switch to Edit' : 'Switch to Showcase',
      description:
        viewMode === 'showcase'
          ? 'Return to the arrangement and its editors'
          : 'Watch the arrangement perform full screen',
      run: workspace.toggleViewMode,
    },
    ...(viewMode === 'showcase'
      ? [
          {
            section: 'VIEW',
            label: 'Clean display',
            description: 'Hide everything but the Showcase',
            run: () => workspace.setShowcaseClean(true),
          },
        ]
      : []),
    ...(onOpenMobileView
      ? [
          {
            section: 'VIEW',
            label: 'Mobile view',
            description: 'Open the phone-sized view for this session',
            run: onOpenMobileView,
          },
        ]
      : []),
    ...(atComputer
      ? [
          {
            section: 'PROJECT',
            label: 'Import Project…',
            description: 'Import a .riffra project package',
            run: () => void project.importPackage(),
          },
          {
            section: 'PROJECT',
            label: 'Export Project…',
            description: 'Save a .riffra project package',
            run: () => void project.exportPackage(),
          },
          {
            section: 'SETTINGS',
            label: 'Check for Updates',
            description: 'Check GitHub Releases for a newer Riffra',
            run: () => void appUpdate.checkNow(),
          },
          {
            section: 'SETTINGS',
            label: 'Audio Settings',
            description: 'Configure driver and Windows devices',
            run: () => onAudioSettingsOpenChange(true),
          },
        ]
      : []),
  ];
  return (
    <main className={clsx(shellStyles.appShell, clean && shellStyles.clean)}>
      {!clean && (
        <GlobalControlBar
          onOpenCommand={() => onCommandOpenChange(true)}
          onOpenAudioSettings={() => onAudioSettingsOpenChange(true)}
          onOpenMobileView={onOpenMobileView}
          audioSettingsOpen={audioSettingsOpen}
        />
      )}

      {audioSettingsOpen && hostConnected && (
        <AudioSettingsDialog onClose={() => onAudioSettingsOpenChange(false)} />
      )}

      {!clean && <NoticeBar />}

      {viewMode === 'showcase' ? (
        <div className={shellStyles.showcaseBody}>
          <ProjectBoundRegion>
            <ShowcaseWorkspace />
          </ProjectBoundRegion>
        </div>
      ) : (
        <AppBodyLayout
          browser={<BrowserPanel onApply={(placement) => void placeAtPlayhead(placement)} />}
          properties={
            <ProjectBoundRegion>
              <PropertiesPanel />
            </ProjectBoundRegion>
          }
        >
          <section className={shellStyles.workspace}>
            <ProjectBoundRegion>
              <EditorWorkspace onOpenMixdown={() => onMixdownSessionIdChange(session.sessionId)} />
            </ProjectBoundRegion>
          </section>
        </AppBodyLayout>
      )}

      {mixdownSessionId === session.sessionId && hostConnected && (
        <MixdownDialog
          key={session.sessionId}
          session={session}
          work={work}
          onClose={() => onMixdownSessionIdChange(null)}
        />
      )}

      <WorkspaceWait />

      {commandOpen && hostConnected && (
        <CommandPalette items={commandItems} onClose={() => onCommandOpenChange(false)} />
      )}

      <ToastStack />
    </main>
  );
}
