import { playbackProblem } from '@/app/status/model/runtime-status';
import { isEngineTransitionMuteActive } from '@/model/audio-status';
import { selectBoot, selectHostReady, useMirror, useSessionActions } from '@/session';
import { Notice } from '@/shared/ui/message/Notice';
import { useShallow } from 'zustand/react/shallow';

function plural(count: number, noun: string) {
  return `${count} ${noun}${count === 1 ? '' : 's'}`;
}

export function PlaybackNotice() {
  const mirror = useMirror(
    useShallow((state) => ({
      runtimeProjection: state.runtimeProjection,
      runtimeProjectionFailure: state.runtimeProjectionFailure,
      projectionRetrying: state.projectionRetrying,
      runtimeStarted: state.runtimeStarted,
      runtimeStartupFinished: state.runtimeStartupFinished,
      audioStatus: state.audioStatus,
    })),
  );
  const { runtime, audio } = useSessionActions();
  const safeMode = useMirror((state) => selectBoot(state)?.safeMode ?? false);
  const hostConnected = useMirror(selectHostReady);
  if (safeMode) return null;
  const problem = playbackProblem(mirror);
  if (problem) {
    if (problem.kind === 'failed') {
      return (
        <Notice
          tone="danger"
          title="Playback is out of sync"
          message={problem.message}
          actions={[
            {
              label: 'Retry',
              onClick: () => void runtime.retryProjection(),
              disabled: !hostConnected,
            },
          ]}
        />
      );
    }
    const skipped = [
      problem.missingSources ? plural(problem.missingSources, 'missing source') : null,
      problem.missingDevices ? plural(problem.missingDevices, 'missing device') : null,
      problem.quarantinedDevices ? plural(problem.quarantinedDevices, 'crashed device') : null,
    ]
      .filter(Boolean)
      .join(' and ');
    return (
      <Notice
        tone="warning"
        title="Playback skips unavailable items"
        message={
          problem.quarantinedDevices
            ? `Playback continues without ${skipped}. A plugin that crashed the audio engine stays bypassed until the application restarts.`
            : `Playback continues without ${skipped}.`
        }
      />
    );
  }
  if (mirror.runtimeStartupFinished && !mirror.runtimeStarted) {
    return (
      <Notice
        tone="danger"
        title="Audio startup did not finish"
        message={mirror.audioStatus.message || 'The audio engine could not restore playback.'}
        actions={[
          {
            label: 'Retry startup',
            onClick: () => void audio.retryStartup(),
            disabled: !hostConnected,
          },
        ]}
      />
    );
  }
  const recoverAction = [
    { label: 'Recover audio', onClick: () => void audio.recover(), disabled: !hostConnected },
  ];
  if (mirror.audioStatus.state === 'faulted') {
    return (
      <Notice
        tone="danger"
        title="Audio engine fault"
        message={mirror.audioStatus.message || 'The audio engine stopped unexpectedly.'}
        actions={recoverAction}
      />
    );
  }
  if (
    mirror.runtimeStartupFinished &&
    mirror.runtimeProjection.state !== 'preparing' &&
    mirror.audioStatus.state === 'muted' &&
    isEngineTransitionMuteActive(mirror.audioStatus)
  ) {
    return (
      <Notice
        tone="warning"
        title="Audio is muted"
        message={
          mirror.audioStatus.message ||
          'The audio engine transition has not finished; output stays muted.'
        }
        actions={recoverAction}
      />
    );
  }
  return null;
}
