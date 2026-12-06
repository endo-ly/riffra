import { useSession } from '@/session/session-context';
import { Notice } from '@/shared/ui/message/Notice';

/** The revision the Host plays instead of the head, and the way back to it. */
export function AuditionNotice() {
  const audition = useSession((state) => state.history.audition);
  const stopAudition = useSession((state) => state.history.stopAudition);
  if (
    (audition.state !== 'live' && audition.state !== 'rendered') ||
    audition.revision === undefined
  ) {
    return null;
  }
  return (
    <Notice
      tone="info"
      title={`Playing version #${audition.revision}`}
      message="The timeline still shows the current version."
      actions={[{ label: 'Back to current', onClick: () => void stopAudition() }]}
    />
  );
}
