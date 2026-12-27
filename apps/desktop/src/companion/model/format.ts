import type { AuditionVersion } from './audition';

const revisionTimeFormat = new Intl.DateTimeFormat(undefined, {
  month: 'short',
  day: 'numeric',
  hour: '2-digit',
  minute: '2-digit',
  hour12: false,
});

export function formatRevisionTime(createdAtMs: number): string {
  if (!Number.isFinite(createdAtMs) || createdAtMs <= 0) return '—';
  return revisionTimeFormat.format(new Date(createdAtMs));
}

export function formatPlaybackTime(seconds: number): string {
  const safe = Number.isFinite(seconds) && seconds > 0 ? Math.floor(seconds) : 0;
  const minutes = Math.floor(safe / 60);
  return `${minutes}:${String(safe % 60).padStart(2, '0')}`;
}

export function revisionOptionLabel(revision: AuditionVersion, head: number | null): string {
  if (typeof revision === 'number') return `Version #${revision}`;
  return head === null ? 'Current' : `Current (#${head})`;
}
