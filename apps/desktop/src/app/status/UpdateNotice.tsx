import { useMirror, useSessionActions } from '@/session';
import { Notice } from '@/shared/ui/message/Notice';

export function UpdateNotice() {
  const appUpdate = useMirror((mirror) => mirror.appUpdate);
  const { install, postpone } = useSessionActions().appUpdate;
  const version = appUpdate.availableVersion;
  if (!version || appUpdate.postponed) return null;
  return (
    <Notice
      tone="info"
      title="Update available"
      message={`Riffra ${version} can be installed. The session stays untouched until you restart.`}
      actions={[
        {
          label: appUpdate.installing ? 'Installing…' : 'Update & restart',
          onClick: () => void install(),
          disabled: appUpdate.installing,
        },
        {
          label: 'Later',
          onClick: postpone,
          disabled: appUpdate.installing,
        },
      ]}
    />
  );
}
