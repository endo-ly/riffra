import type { BackgroundJobStatus } from '@/model/generated';
import { selectHostReady, useMirror, useSessionActions } from '@/session';
import { Notice } from '@/shared/ui/message/Notice';

const JOB_TITLES: Record<BackgroundJobStatus['kind'], string> = {
  scan: 'Scanning plug-ins',
  render: 'Rendering',
  renderStems: 'Rendering stems',
  renderCapture: 'Rendering capture',
  analysisMeasure: 'Measuring',
  analysisLevels: 'Analyzing levels',
  audition: 'Preparing audition',
};

export function BackgroundJobNotice() {
  const job = useMirror(({ foregroundJobId, jobsById }) =>
    foregroundJobId ? jobsById[foregroundJobId] : undefined,
  );
  const { cancel } = useSessionActions().jobs;
  const hostConnected = useMirror(selectHostReady);
  if (!job || !['queued', 'running', 'cancelling'].includes(job.state)) return null;
  return (
    <Notice
      tone="info"
      title={JOB_TITLES[job.kind]}
      message={job.message}
      progress={
        job.progress === null
          ? undefined
          : { ratio: job.progress, label: `${Math.round(job.progress * 100)}%` }
      }
      actions={[
        {
          label: job.state === 'cancelling' ? 'Cancelling…' : 'Cancel',
          onClick: () => void cancel(),
          disabled: !hostConnected || job.state === 'cancelling',
        },
      ]}
    />
  );
}
