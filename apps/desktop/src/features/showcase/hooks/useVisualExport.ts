import { useCallback } from 'react';
import { saveVisualExportFolder } from '@/native/dialog';
import { selectSession, useMirror, useSessionActions, useSessionApi } from '@/session';
import { joinPath } from '@/shared/path';
import { notify } from '@/shared/notify';

/**
 * Exports the active Project for an external video tool: the visual data and
 * renderer into a new folder, then the master audio beside them.
 */
export function useVisualExport(): () => Promise<void> {
  const api = useSessionApi();
  const runJob = useSessionActions().jobs.run;
  const projectName = useMirror((mirror) => selectSession(mirror)?.projectName?.trim());
  const defaultName = projectName ? `${projectName}-visual` : 'riffra-visual';

  return useCallback(async () => {
    let path: string | null;
    try {
      path = await saveVisualExportFolder(defaultName);
    } catch (error) {
      notify.error('File dialog could not open', { cause: error });
      return;
    }
    if (!path) return;
    await runJob(
      async () => {
        const exported = await api.exportVisual(path);
        return api.startRenderJob({
          range: { kind: 'entireArrangement' },
          trackId: null,
          normalize: false,
          outputPath: joinPath(exported.path, 'master.wav'),
        });
      },
      () => notify.success('Exported for video', { message: path }),
      (message) => notify.error('Could not export for video', { message }),
    );
  }, [api, runJob, defaultName]);
}
