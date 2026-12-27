import { useAtComputer, useMirror } from '@/session';
import { Notice } from '@/shared/ui/message/Notice';

/** Tells someone back at the computer why it plays nothing. */
export function OutputSilencedNotice() {
  const atComputer = useAtComputer();
  const silenced = useMirror((mirror) => mirror.audioStatus.deviceSilenced);
  if (!atComputer || !silenced) return null;
  return <Notice tone="info" title="Computer speakers are off while another device is listening" />;
}
