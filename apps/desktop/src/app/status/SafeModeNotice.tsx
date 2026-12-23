import { selectBoot, useMirror } from '@/session';
import { Notice } from '@/shared/ui/message/Notice';

export function SafeModeNotice() {
  const safeMode = useMirror((mirror) => selectBoot(mirror)?.safeMode ?? false);
  if (!safeMode) return null;
  return (
    <Notice
      tone="warning"
      title="Safe mode"
      message={
        <>
          VST3, MIDI input, driver changes, live preview and recording are isolated. Restart without{' '}
          <code>--safe-mode</code> to reconnect devices.
        </>
      }
    />
  );
}
