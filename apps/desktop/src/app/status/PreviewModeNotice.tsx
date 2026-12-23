import { selectBoot, useMirror } from '@/session';
import { Notice } from '@/shared/ui/message/Notice';

export function PreviewModeNotice() {
  const nativeAvailable = useMirror((mirror) => selectBoot(mirror)?.nativeAvailable ?? true);
  if (nativeAvailable) return null;
  return (
    <Notice
      tone="info"
      title="Browser preview"
      message="Native audio, VST3, MIDI and recording are unavailable. Open the desktop app to use them."
    />
  );
}
