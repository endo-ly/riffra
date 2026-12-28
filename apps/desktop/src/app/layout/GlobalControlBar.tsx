import clsx from 'clsx';
import type { AudioStatus } from '@/model/generated';
import {
  selectHostReady,
  useActiveSession,
  useAtComputer,
  useAudioFeedbackSuspected,
  useMirror,
  useSessionActions,
  useView,
  type WorkspaceViewMode,
} from '@/session';
import {
  isEmergencyMuteActive,
  isEngineTransitionMuteActive,
  isOutputOverloadActive,
} from '@/model/audio-status';

import { AudioMonitor } from '@/features/audio/AudioMonitor';
import { TransportControls } from '@/features/transport/TransportControls';
import { Icon } from '@/shared/ui/Icon';
import { preparationLabel } from '@/app/status/model/runtime-status';
import { ProjectHostSelector } from '@/features/project/ProjectHostSelector';
import { RigControl } from '@/features/rig/RigControl';
import { ShowcaseControls } from '@/features/showcase/ShowcaseControls';
import styles from './GlobalControlBar.module.css';

interface GlobalControlBarProps {
  onOpenCommand: () => void;
  onOpenAudioSettings: () => void;
  onOpenMobileView?: () => void;
  audioSettingsOpen: boolean;
  projectHostOpen: boolean;
  onProjectHostOpenChange: (open: boolean) => void;
}

const VIEW_MODES: readonly {
  mode: WorkspaceViewMode;
  label: string;
  icon: string;
  title: string;
}[] = [
  { mode: 'edit', label: 'Edit', icon: 'pencil', title: 'Edit the arrangement (V)' },
  { mode: 'showcase', label: 'Showcase', icon: 'showcase', title: 'Watch in Showcase (V)' },
];

export function GlobalControlBar(ui: GlobalControlBarProps) {
  const atComputer = useAtComputer();
  const hostConnected = useMirror(selectHostReady);
  const projectSwitching = useMirror((mirror) => mirror.projectSwitching);
  const audio = useMirror((mirror) => mirror.audioStatus);
  const historyState = useActiveSession((active) => active.canonical.history);
  const actions = useSessionActions();
  const viewMode = useView((view) => view.workspace.viewMode);
  const liveFeedbackSuspected = useAudioFeedbackSuspected();
  const preparation = useMirror(preparationLabel);
  const startupFinished = useMirror((mirror) => mirror.runtimeStartupFinished);
  const preparing = useMirror((mirror) => mirror.runtimeProjection.state === 'preparing');
  const engineTransitionStuck =
    startupFinished && !preparing && audio.state === 'muted' && isEngineTransitionMuteActive(audio);
  const props = {
    ...ui,
    audio,
    historyState,
    hostConnected,
    projectSwitching,
    viewMode,
    onSetViewMode: actions.workspace.setViewMode,
    isMuted: isEmergencyMuteActive(audio),
    onUndo: actions.project.undo,
    onRedo: actions.project.redo,
    onToggleMute: actions.audio.toggleMute,
    onResetFeedback: actions.audio.resetFeedback,
    onResetOutputOverload: actions.audio.resetOutputOverload,
    onRecover: actions.audio.recover,
  };
  const audioStateLabel = getAudioStateLabel(props.audio.state);
  const audioDetail = props.audio.feedbackSuspected
    ? props.audio.message
    : liveFeedbackSuspected
      ? 'Feedback detected'
      : (preparation ??
        (props.audio.state === 'faulted' || props.audio.state === 'muted'
          ? props.audio.message
          : [
              props.audio.driver,
              props.audio.roundTripMs !== null ? `${props.audio.roundTripMs.toFixed(1)} ms` : null,
            ]
              .filter(Boolean)
              .join(' · ')));

  return (
    <header
      className={clsx(styles.controlBar, !props.hostConnected && styles.disconnected)}
      aria-label="Global controls"
      data-global-control-bar
    >
      <div className={styles.projectControls}>
        <ProjectHostSelector
          open={props.projectHostOpen}
          onOpenChange={props.onProjectHostOpenChange}
        />
        {props.viewMode === 'showcase' ? (
          <ShowcaseControls className={styles.showcaseControls} />
        ) : (
          <fieldset
            className={styles.projectHostBoundControls}
            disabled={!props.hostConnected || props.projectSwitching}
          >
            <div className={styles.historyControls} role="group" aria-label="History">
              <button
                type="button"
                aria-label="Undo"
                title="Undo (Ctrl+Z)"
                disabled={!props.historyState.canUndo}
                onClick={() => void props.onUndo()}
              >
                <Icon name="undo" />
              </button>
              <button
                type="button"
                aria-label="Redo"
                title="Redo (Ctrl+Y)"
                disabled={!props.historyState.canRedo}
                onClick={() => void props.onRedo()}
              >
                <Icon name="redo" />
              </button>
            </div>
          </fieldset>
        )}
        {atComputer && (
          <>
            <span className={styles.divider} aria-hidden="true" />
            <fieldset
              className={clsx(styles.rigControls, styles.hostBoundControls)}
              disabled={!props.hostConnected}
            >
              <RigControl />
            </fieldset>
          </>
        )}
        <span className={styles.divider} aria-hidden="true" />
        <div className={styles.viewModeControls} role="group" aria-label="View mode">
          {VIEW_MODES.map((option) => (
            <button
              key={option.mode}
              type="button"
              aria-label={option.label}
              aria-pressed={props.viewMode === option.mode}
              title={option.title}
              onClick={() => props.onSetViewMode(option.mode)}
            >
              <Icon name={option.icon} />
            </button>
          ))}
        </div>
        {props.onOpenMobileView && (
          <button
            type="button"
            className={styles.mobileViewButton}
            aria-label="Mobile view"
            title="Switch to the mobile view"
            onClick={props.onOpenMobileView}
          >
            <Icon name="mobile" />
          </button>
        )}
      </div>

      <fieldset
        className={clsx(styles.transportControls, styles.hostBoundControls)}
        disabled={!props.hostConnected || props.projectSwitching}
      >
        <TransportControls />
      </fieldset>

      <fieldset
        className={clsx(styles.audioControls, styles.hostBoundControls)}
        disabled={!props.hostConnected}
      >
        <div className={styles.audioControlGroup} aria-disabled={props.projectSwitching}>
          <AudioMonitor disabled={props.projectSwitching} />
          <button
            type="button"
            className={styles.commandTrigger}
            disabled={props.projectSwitching}
            onClick={props.onOpenCommand}
            aria-label="Search or command"
            title="Search or command (Ctrl K)"
          >
            <Icon name="search" />
          </button>
          {atComputer && (
            <button
              type="button"
              className={clsx(
                styles.audioStatus,
                styles[props.audio.state],
                props.audioSettingsOpen && styles.open,
              )}
              disabled={props.projectSwitching}
              onClick={props.onOpenAudioSettings}
              aria-label={`Open Audio Settings: ${audioStateLabel}`}
              aria-haspopup="dialog"
              aria-expanded={props.audioSettingsOpen}
              title="Open Audio Settings"
              data-audio-settings-trigger
            >
              <span className={styles.audioStatusDot} />
              <span className={styles.audioStatusText}>
                <strong>{audioStateLabel}</strong>
                {audioDetail && <small>{audioDetail}</small>}
              </span>
            </button>
          )}
        </div>
        <button
          type="button"
          className={clsx(styles.emergencyButton, props.isMuted && styles.active)}
          onClick={() => void props.onToggleMute()}
          aria-label={props.isMuted ? 'UNMUTE' : 'MUTE'}
          aria-pressed={props.isMuted}
          title={props.isMuted ? 'Unmute' : 'Emergency mute'}
        >
          MUTE
        </button>
        {props.audio.feedbackSuspected && (
          <button
            type="button"
            className={styles.emergencyButton}
            onClick={() => void props.onResetFeedback()}
            aria-label="Reset feedback protection"
            title="Reset feedback protection"
          >
            Reset feedback
          </button>
        )}
        {isOutputOverloadActive(props.audio) && (
          <button
            type="button"
            className={styles.emergencyButton}
            onClick={() => void props.onResetOutputOverload()}
            aria-label="Reset output overload protection"
            title="Reset output overload protection"
          >
            Reset overload
          </button>
        )}
        {(props.audio.state === 'faulted' || engineTransitionStuck) && (
          <button
            type="button"
            className={styles.emergencyButton}
            onClick={() => void props.onRecover()}
            aria-label="Recover audio"
            title="Recover audio"
          >
            Recover
          </button>
        )}
      </fieldset>
    </header>
  );
}

function getAudioStateLabel(state: AudioStatus['state']) {
  switch (state) {
    case 'ready':
      return 'Ready';
    case 'starting':
      return 'Starting';
    case 'muted':
      return 'Muted';
    case 'faulted':
      return 'Fault';
    case 'offline':
      return 'Offline';
  }
}
