import { useEffect, useRef, useState } from 'react';
import type { PluginEntry } from '@/model/generated';
import { useSession } from '@/session/session-context';
import { notify } from '@/shared/notify';
import controls from '@/shared/ui/controls.module.css';
import styles from './Devices.module.css';

function formatWarmUp(seconds: number | null): string {
  return seconds === null ? '' : String(seconds);
}

export function HostingOptionsEditor({ plugin }: { plugin: PluginEntry }) {
  const setPluginOwnScore = useSession((state) => state.catalog.setPluginOwnScore);
  const setPluginRealtimeWarmUp = useSession((state) => state.catalog.setPluginRealtimeWarmUp);
  const offRef = useRef<HTMLButtonElement>(null);
  const latestWarmUp = useRef(plugin.realtimeWarmUpSeconds);
  latestWarmUp.current = plugin.realtimeWarmUpSeconds;
  const [saving, setSaving] = useState(false);
  const [warmUpDraft, setWarmUpDraft] = useState(() => formatWarmUp(plugin.realtimeWarmUpSeconds));

  useEffect(() => {
    setWarmUpDraft(formatWarmUp(plugin.realtimeWarmUpSeconds));
  }, [plugin.realtimeWarmUpSeconds]);

  const run = async (operation: () => Promise<unknown>) => {
    setSaving(true);
    try {
      await operation();
    } finally {
      setSaving(false);
    }
  };

  const updateOwnScore = (playsOwnScore: boolean) => {
    void run(() => setPluginOwnScore(plugin.id, playsOwnScore));
  };

  const updateWarmUp = (warmUpSeconds: number | null) => {
    void run(async () => {
      const updated = await setPluginRealtimeWarmUp(plugin.id, warmUpSeconds);
      setWarmUpDraft(formatWarmUp(updated ? updated.realtimeWarmUpSeconds : latestWarmUp.current));
    });
  };

  const commitWarmUp = (raw: string) => {
    if (saving) return;
    const trimmed = raw.trim();
    const warmUpSeconds = trimmed === '' ? null : Number(trimmed);
    if (
      warmUpSeconds !== null &&
      (!Number.isFinite(warmUpSeconds) || warmUpSeconds < 0 || warmUpSeconds > 60)
    ) {
      notify.error('Realtime warm-up must be between 0 and 60 seconds');
      setWarmUpDraft(formatWarmUp(plugin.realtimeWarmUpSeconds));
      return;
    }
    if (warmUpSeconds === plugin.realtimeWarmUpSeconds) {
      setWarmUpDraft(formatWarmUp(plugin.realtimeWarmUpSeconds));
      return;
    }
    updateWarmUp(warmUpSeconds);
  };

  const warmUpId = `realtime-warm-up-${plugin.id}`;
  return (
    <div className={styles.hostingOptions} role="group" aria-label="Hosting Options">
      <span className={styles.hostingTitle}>Hosting Options</span>
      <label className={styles.hostingOption}>
        <input
          type="checkbox"
          role="switch"
          className={controls.switch}
          checked={plugin.playsOwnScore}
          disabled={saving}
          onChange={(event) => updateOwnScore(event.currentTarget.checked)}
        />
        Plays own score
      </label>
      <div className={styles.hostingWarmUp}>
        <label htmlFor={warmUpId}>Realtime warm-up (s)</label>
        <span className={styles.hostingWarmUpWell}>
          <input
            id={warmUpId}
            type="number"
            inputMode="decimal"
            min={0}
            max={60}
            step="any"
            placeholder="OFF"
            value={warmUpDraft}
            disabled={saving}
            onChange={(event) => setWarmUpDraft(event.currentTarget.value)}
            onBlur={(event) => {
              if (event.relatedTarget === offRef.current) return;
              commitWarmUp(event.currentTarget.value);
            }}
            onKeyDown={(event) => {
              if (event.key !== 'Enter') return;
              event.preventDefault();
              event.currentTarget.blur();
            }}
          />
          <small>s</small>
        </span>
        <button
          ref={offRef}
          type="button"
          className={controls.smallButton}
          disabled={saving || plugin.realtimeWarmUpSeconds === null}
          onClick={() => updateWarmUp(null)}
        >
          OFF
        </button>
      </div>
    </div>
  );
}
