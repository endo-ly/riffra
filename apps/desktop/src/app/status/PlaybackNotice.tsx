import { playbackProblem } from '@/app/status/model/runtime-status';
import { isEngineTransitionMuteActive } from '@/model/audio-status';
import { useSession } from '@/session/session-context';
import { selectHostReady } from '@/session/selectors';
import { Notice } from '@/shared/ui/message/Notice';

function plural(count: number, noun: string) {
  return `${count} ${noun}${count === 1 ? '' : 's'}`;
}

export function PlaybackNotice() {
  const runtime = useSession((state) => state.runtime);
  const audio = useSession((state) => state.audio);
  const safeMode = useSession((state) => state.project.boot?.safeMode ?? false);
  const hostConnected = useSession(selectHostReady);
  if (safeMode) return null;
  const problem = playbackProblem(runtime);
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
  if (runtime.startupFinished && !runtime.started) {
    return (
      <Notice
        tone="danger"
        title="Audio startup did not finish"
        message={audio.status.message || 'The audio engine could not restore playback.'}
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
  if (audio.status.state === 'faulted') {
    return (
      <Notice
        tone="danger"
        title="Audio engine fault"
        message={audio.status.message || 'The audio engine stopped unexpectedly.'}
        actions={[
          {
            label: 'Recover audio',
            onClick: () => void audio.recover(),
            disabled: !hostConnected,
          },
        ]}
      />
    );
  }
  if (
    runtime.startupFinished &&
    runtime.projection.state !== 'preparing' &&
    audio.status.state === 'muted' &&
    isEngineTransitionMuteActive(audio.status)
  ) {
    return (
      <Notice
        tone="warning"
        title="Audio is muted"
        message={
          audio.status.message ||
          'The audio engine transition has not finished; output stays muted.'
        }
        actions={[
          {
            label: 'Recover audio',
            onClick: () => void audio.recover(),
            disabled: !hostConnected,
          },
        ]}
      />
    );
  }
  return null;
}
