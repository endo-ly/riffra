import { useEffect } from 'react';
import { useSessionQuery } from '@/session';
import { notify } from '@/shared/notify';
import type { AuditionVersion } from './model/audition';
import { revisionOptionLabel } from './model/format';
import type { CompanionAudition } from './useCompanionAudition';
import styles from './ListenScreen.module.css';

interface ListenScreenProps {
  audition: CompanionAudition;
}

function selectionValue(revision: AuditionVersion | null): string {
  if (revision === null) return '';
  return typeof revision === 'number' ? String(revision) : revision;
}

function parseSelection(value: string): AuditionVersion | null {
  if (value === '') return null;
  if (value === 'head') return 'head';
  const numeric = Number(value);
  return Number.isFinite(numeric) ? numeric : null;
}

function VersionSelect({
  slot,
  value,
  versions,
  head,
  allowNone,
  onChange,
}: {
  slot: 'a' | 'b';
  value: AuditionVersion | null;
  versions: readonly number[];
  head: number | null;
  allowNone: boolean;
  onChange: (value: AuditionVersion | null) => void;
}) {
  const label = slot.toUpperCase();
  return (
    <label className={styles.versionField}>
      <span className={styles.slotLabel}>{label}</span>
      <select
        className={styles.select}
        aria-label={`Version ${label}`}
        value={selectionValue(value)}
        onChange={(event) => onChange(parseSelection(event.currentTarget.value))}
      >
        {allowNone && <option value="">None</option>}
        <option value="head">{revisionOptionLabel('head', head)}</option>
        {versions.map((number) => (
          <option key={number} value={number}>
            {revisionOptionLabel(number, head)}
          </option>
        ))}
      </select>
    </label>
  );
}

export function ListenScreen({ audition }: ListenScreenProps) {
  const history = useSessionQuery('historyList');
  useEffect(() => {
    if (history.error) notify.error('Versions could not be loaded', { cause: history.error });
  }, [history.error]);
  const head = audition.head;
  const numbers = new Set<number>();
  for (const entry of history.data?.entries ?? []) {
    if (entry.number !== head) numbers.add(entry.number);
  }
  for (const revision of [audition.versionA, audition.versionB]) {
    if (typeof revision === 'number') numbers.add(revision);
  }
  const versions = [...numbers].sort((left, right) => right - left);
  return (
    <section className={styles.screen} aria-label="Listen">
      <div className={styles.versions}>
        <VersionSelect
          slot="a"
          value={audition.versionA}
          versions={versions}
          head={head}
          allowNone={false}
          onChange={(revision) => audition.selectVersion('a', revision)}
        />
        <VersionSelect
          slot="b"
          value={audition.versionB}
          versions={versions}
          head={head}
          allowNone
          onChange={(revision) => audition.selectVersion('b', revision)}
        />
      </div>
      {audition.versionB !== null && (
        <div className={styles.switcher} role="group" aria-label="Audition version">
          {(['a', 'b'] as const).map((slot) => (
            <button
              key={slot}
              type="button"
              className={styles.switch}
              aria-pressed={audition.activeSlot === slot}
              onClick={() => audition.selectSlot(slot)}
            >
              {slot.toUpperCase()}
            </button>
          ))}
        </div>
      )}
    </section>
  );
}
