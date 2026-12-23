import { selectBoot, useMirror } from '@/session';
import { Notice } from '@/shared/ui/message/Notice';

export function RecoveryNotice() {
  const recovered = useMirror((mirror) => selectBoot(mirror)?.recovered);
  if (!recovered) return null;
  return (
    <Notice
      tone="info"
      title="Recovered project"
      message="The latest version could not be read. Riffra opened the newest readable version."
    />
  );
}
