import clsx from 'clsx';
import { useShallow } from 'zustand/react/shallow';
import type { AudioStatus } from '@/model/generated';
import { useSession } from '@/session/session-context';
import { selectHostReady } from '@/session/selectors';
import type { WorkspaceViewMode } from '@/session/slices/workspace';
import { isEmergencyMuteActive, isEngineTransitionMuteActive } from '@/model/audio-status';
import { useAudioFeedbackSuspected } from '@/session/audio-meters';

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
  audioSettingsOpen: boolean;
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
  const project = useSession((state) => state.project);
  const hostConnected = useSession(selectHostReady);
  const audio = useSession((state) => state.audio.status);
  const audioActions = useSession(
    useShallow((state) => ({
      toggleMute: state.audio.toggleMute,
      resetFeedback: state.audio.resetFeedback,
      recover: state.audio.recover,
    })),
  );
  const viewMode = useSession((state) => state.workspace.viewMode);
  const setViewMode = useSession((state) => state.workspace.setViewMode);
  const liveFeedbackSuspected = useAudioFeedbackSuspected();
  const preparation = useSession((state) => preparationLabel(state.runtime));
  const startupFinished = useSession((state) => state.runtime.startupFinished);
  const preparing = useSession((state) => state.runtime.projection.state === 'preparing');
  const engineTransitionStuck =
    startupFinished && !preparing && audio.state === 'muted' && isEngineTransitionMuteActive(audio);
  const props = {
    ...ui,
    audio,
    historyState: project.boot!.canonical.history,
    hostConnected,
    projectSwitching: project.switching,
    viewMode,
    onSetViewMode: setViewMode,
    isMuted: isEmergencyMuteActive(audio),
    onUndo: project.undo,
    onRedo: project.redo,
    onToggleMute: audioActions.toggleMute,
    onResetFeedback: audioActions.resetFeedback,
    onRecover: audioActions.recover,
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
        <ProjectHostSelector />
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
        <span className={styles.divider} aria-hidden="true" />
        <fieldset
          className={clsx(styles.rigControls, styles.hostBoundControls)}
          disabled={!props.hostConnected}
        >
          <RigControl />
        </fieldset>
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
