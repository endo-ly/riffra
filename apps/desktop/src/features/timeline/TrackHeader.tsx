import { useEffect, useState } from 'react';
import type { MonitoringState, TrackWork } from '@/model/generated';
import { useAtComputer, useChannelMixValue, useSessionApi } from '@/session';
import { asTrackId } from '@/model/ids';
import { MIX_GAIN_DB, MIX_PAN } from '@/model/mix';
import { ValueSlider } from '@/shared/ui/ValueSlider';
import { formatGainDb, formatPan } from '@/model/mix';
import { Icon } from '@/shared/ui/Icon';
import type { ContextMenuItem } from '@/shared/ui/ContextMenu';
import { MenuButton } from '@/shared/ui/MenuButton';
import { usePointerGesture } from '@/shared/hooks/usePointerGesture';
import type { TrackSize } from '@/features/timeline/model/timeline-layout';
import type { TimelineTrackProps } from './TimelineTrack';
import styles from './TrackHeader.module.css';

interface PendingTrackValues {
  muted?: boolean;
  solo?: boolean;
  armed?: boolean;
  monitoring?: MonitoringState;
}

interface TrackHeaderProps extends TimelineTrackProps {
  trackWork: TrackWork;
  inaudible: boolean;
}

export function TrackHeader(props: TrackHeaderProps) {
  const api = useSessionApi();
  const canRecord = useAtComputer();
  const { trackWork } = props;
  const gain = useChannelMixValue(props.track, 'gainDb', { sessionId: props.sessionId });
  const pan = useChannelMixValue(props.track, 'pan', { sessionId: props.sessionId });
  const startGesture = usePointerGesture();
  const [renaming, setRenaming] = useState(false);
  const [dropHint, setDropHint] = useState<'before' | 'after' | null>(null);
  const [pendingTrackValues, setPendingTrackValues] = useState<PendingTrackValues>({});

  useEffect(() => {
    setPendingTrackValues((current) => {
      const next = { ...current };
      if (next.muted === trackWork.muted) delete next.muted;
      if (next.solo === trackWork.solo) delete next.solo;
      if (next.armed === trackWork.armed) delete next.armed;
      if (next.monitoring === trackWork.monitoring) delete next.monitoring;
      return next;
    });
  }, [trackWork.armed, trackWork.monitoring, trackWork.muted, trackWork.solo]);

  const commitTrackValue = (
    field: 'muted' | 'solo' | 'armed' | 'monitoring',
    value: boolean | MonitoringState,
  ) => {
    setPendingTrackValues((current) => ({ ...current, [field]: value }));
    const patch =
      field === 'muted'
        ? { muted: value as boolean }
        : field === 'solo'
          ? { solo: value as boolean }
          : field === 'armed'
            ? { armed: value as boolean }
            : { monitoring: value as MonitoringState };
    void props.onCommit(api.updateTrack(props.track.id, patch)).then(() => {
      setPendingTrackValues((current) => {
        if (current[field] !== value) return current;
        const next = { ...current };
        delete next[field];
        return next;
      });
    });
  };

  // Volume shows from the default height up; pan joins it on large tracks.
  const showVolume = props.trackSize !== 'compact';
  const showPan = props.trackSize === 'large';

  const onResizePointerDown = (event: React.PointerEvent<HTMLDivElement>) => {
    event.preventDefault();
    event.stopPropagation();
    const sizes: TrackSize[] = ['compact', 'normal', 'large'];
    const startIndex = sizes.indexOf(props.trackSize);
    const startY = event.clientY;
    let lastIndex = startIndex;
    startGesture(event, {
      onMove: (pointer) => {
        const delta = pointer.clientY - startY;
        const targetIndex = Math.max(
          0,
          Math.min(sizes.length - 1, startIndex + Math.round(delta / 25)),
        );
        const size = sizes[targetIndex];
        if (size && targetIndex !== lastIndex) {
          lastIndex = targetIndex;
          props.onSetTrackSize(props.track.id, size);
        }
      },
      onEnd: () => undefined,
    });
  };

  const activeMonitoring = pendingTrackValues.monitoring ?? trackWork.monitoring;
  const muted = pendingTrackValues.muted ?? trackWork.muted;
  const solo = pendingTrackValues.solo ?? trackWork.solo;
  const monitoringClass =
    activeMonitoring === 'auto' ? styles.monAuto : activeMonitoring === 'on' ? styles.monOn : '';
  const fxCount = props.track.effects.length;

  const trackMenuItems: ContextMenuItem[] = [
    { label: 'Duplicate', onClick: () => props.onDuplicate(props.track.id) },
    { separator: true },
    { label: 'Delete', danger: true, onClick: () => props.onDelete(props.track.id) },
  ];

  return (
    <>
      <aside
        className={styles.trackHeader}
        data-selected={props.selected || undefined}
        data-focused={props.focused || undefined}
        data-inaudible={props.inaudible || undefined}
        data-drop={dropHint ?? undefined}
        onClick={(event) => {
          if (!(event.target as HTMLElement).closest('button, input')) {
            props.onSelectTrack(props.track.id);
          }
        }}
        onDragOver={(event) => {
          if (!event.dataTransfer.types.includes('application/x-riffra-track')) return;
          event.preventDefault();
          event.dataTransfer.dropEffect = 'move';
          const bounds = event.currentTarget.getBoundingClientRect();
          setDropHint(event.clientY < bounds.top + bounds.height / 2 ? 'before' : 'after');
        }}
        onDragLeave={(event) => {
          if (event.currentTarget.contains(event.relatedTarget as Node)) return;
          setDropHint(null);
        }}
        onDrop={(event) => {
          const sourceTrackId = event.dataTransfer.getData('application/x-riffra-track');
          setDropHint(null);
          if (!sourceTrackId) return;
          event.preventDefault();
          event.stopPropagation();
          const bounds = event.currentTarget.getBoundingClientRect();
          props.onReorder(
            asTrackId(sourceTrackId),
            props.trackIndex,
            event.clientY >= bounds.top + bounds.height / 2,
          );
        }}
      >
        <div
          className={styles.trackIdentity}
          draggable
          title="Drag to reorder track"
          onDragStart={(event) => {
            event.dataTransfer.effectAllowed = 'move';
            event.dataTransfer.setData('application/x-riffra-track', props.track.id);
          }}
          onDragEnd={() => setDropHint(null)}
        >
          <div className={styles.trackNameRow}>
            <Icon
              name={props.track.kind === 'instrument' ? 'note' : 'wave'}
              className={styles.trackKindIcon}
            />
            {renaming ? (
              <input
                autoFocus
                className={styles.trackNameInput}
                defaultValue={props.track.name}
                onClick={(e) => e.stopPropagation()}
                onBlur={(event) => {
                  const name = event.currentTarget.value.trim();
                  if (name && name !== props.track.name) props.onRename(props.track.id, name);
                  setRenaming(false);
                }}
                onKeyDown={(event) => {
                  if (event.key === 'Enter') {
                    const name = event.currentTarget.value.trim();
                    if (name && name !== props.track.name) props.onRename(props.track.id, name);
                    setRenaming(false);
                  }
                  if (event.key === 'Escape') setRenaming(false);
                }}
              />
            ) : (
              <span
                className={styles.trackName}
                onDoubleClick={(event) => {
                  event.stopPropagation();
                  setRenaming(true);
                }}
                title={`${props.track.name} — double-click to rename`}
              >
                {props.track.name}
              </span>
            )}
          </div>
        </div>
        <div className={styles.trackSwitches}>
          <button
            className={muted ? styles.muteActive : ''}
            data-state={muted ? 'active' : 'idle'}
            aria-pressed={muted}
            aria-label={`Mute ${props.track.name}`}
            title="Mute"
            onClick={() => commitTrackValue('muted', !muted)}
          >
            M
          </button>
          <button
            className={solo ? styles.soloActive : ''}
            data-state={solo ? 'active' : 'idle'}
            aria-pressed={solo}
            aria-label={`Solo ${props.track.name}`}
            title="Solo"
            onClick={() => commitTrackValue('solo', !solo)}
          >
            S
          </button>
          {canRecord && (
            <>
              <button
                className={`${styles.armButton} ${(pendingTrackValues.armed ?? trackWork.armed) ? styles.armActive : ''}`}
                data-state={(pendingTrackValues.armed ?? trackWork.armed) ? 'active' : 'idle'}
                aria-pressed={Boolean(pendingTrackValues.armed ?? trackWork.armed)}
                aria-label={`${(pendingTrackValues.armed ?? trackWork.armed) ? 'Disarm' : 'Arm'} ${props.track.name} for recording`}
                title={
                  (pendingTrackValues.armed ?? trackWork.armed)
                    ? 'Disarm for recording'
                    : 'Arm for recording'
                }
                onClick={() =>
                  commitTrackValue('armed', !(pendingTrackValues.armed ?? trackWork.armed))
                }
              >
                R
              </button>
              {props.track.kind === 'audio' && (
                <button
                  className={`${styles.monitoringButton} ${monitoringClass}`}
                  data-state={activeMonitoring}
                  aria-label={`Cycle input monitoring for ${props.track.name}`}
                  title={`Input monitoring: ${activeMonitoring.toUpperCase()} (click to cycle)`}
                  onClick={() => {
                    const next =
                      activeMonitoring === 'off'
                        ? 'auto'
                        : activeMonitoring === 'auto'
                          ? 'on'
                          : 'off';
                    commitTrackValue('monitoring', next);
                  }}
                >
                  {activeMonitoring === 'off' ? 'IN' : activeMonitoring === 'auto' ? 'A' : 'ON'}
                </button>
              )}
            </>
          )}
        </div>
        <div className={styles.trackTrailing}>
          <button
            type="button"
            className={styles.fxButton}
            aria-label={`Open ${props.track.name} effects`}
            title={fxCount > 0 ? `Open Devices (${fxCount} effects)` : 'Open Devices'}
            onClick={() => props.onOpenDevices(props.track.id)}
          >
            FX
          </button>
          {!showVolume && (
            <MenuButton label={`${props.track.name} track menu`} items={trackMenuItems} />
          )}
        </div>
        {showVolume && (
          <div className={styles.trackVolumeRow}>
            <ValueSlider
              control={gain}
              range={MIX_GAIN_DB}
              fillOrigin={MIX_GAIN_DB.min}
              ariaLabel={`${props.track.name} gain`}
            />
            <output>{formatGainDb(gain.value)}</output>
            <MenuButton label={`${props.track.name} track menu`} items={trackMenuItems} />
          </div>
        )}
        {showPan && (
          <label className={styles.trackControl}>
            <span>PAN</span>
            <ValueSlider
              control={pan}
              range={MIX_PAN}
              fillOrigin={0}
              ariaLabel={`${props.track.name} pan`}
            />
            <output>{formatPan(pan.value)}</output>
          </label>
        )}
      </aside>
      <div className={styles.resizeHandle} onPointerDown={onResizePointerDown} />
    </>
  );
}
