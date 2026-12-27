import type {
  ArrangementMutationResult,
  AudioStatus,
  CreativeSession,
  Track,
  TrackWork,
} from '@/model/generated';
import { formatGainDb, formatPan } from '@/model/mix';
import {
  selectTrackColor,
  selectTrackWork,
  useAtComputer,
  useChannelMixValue,
  useMirror,
  useSessionApi,
  useSessionCommand,
} from '@/session';
import { MIX_GAIN_DB, MIX_PAN } from '@/model/mix';
import { Icon } from '@/shared/ui/Icon';
import clsx from 'clsx';
import { useCallback, useEffect, useState, type CSSProperties } from 'react';
import { TRACK_COLOR_PALETTE } from '@/model/track-color';
import sharedStyles from './Inspector.module.css';
import styles from './TrackInspector.module.css';
import { MixValueField } from './MixValueField';
import { InlineMessage } from '@/shared/ui/message/InlineMessage';

interface TrackInspectorProps {
  track: Track;
  session: CreativeSession;
  audio: Pick<AudioStatus, 'inputChannels' | 'midiInputs'>;
  onOpenDevices: () => void;
}

export function TrackInspector(props: TrackInspectorProps) {
  const api = useSessionApi();
  const atComputer = useAtComputer();
  const sessionCommit = useSessionCommand();
  const trackWork = useMirror((mirror) => selectTrackWork(mirror, props.track.id));
  const displayColor = useMirror((mirror) => selectTrackColor(mirror, props.track.id));
  const [name, setName] = useState(props.track.name);
  const [colorOpen, setColorOpen] = useState(false);
  const [operationMessage, setOperationMessage] = useState<string | null>(null);
  const gain = useChannelMixValue(props.track, 'gainDb', {
    sessionId: props.session.sessionId,
    onError: setOperationMessage,
  });
  const pan = useChannelMixValue(props.track, 'pan', {
    sessionId: props.session.sessionId,
    onError: setOperationMessage,
  });
  useEffect(() => setName(props.track.name), [props.track.id, props.track.name]);
  const commit = useCallback(
    (operation: Promise<ArrangementMutationResult>) => {
      setOperationMessage(null);
      void sessionCommit(operation, { onError: setOperationMessage });
    },
    [sessionCommit],
  );
  const instrumentTrack = props.track.kind === 'instrument';
  const effectCount = props.track.effects.length;
  const effectSummary =
    effectCount === 0 ? 'No effects' : `${effectCount} effect${effectCount === 1 ? '' : 's'}`;
  const deviceSummary = instrumentTrack
    ? [props.track.instrument?.name ?? 'No instrument', effectSummary]
    : [effectSummary];
  return (
    <div
      className={sharedStyles.inspector}
      style={{ '--track-color': displayColor } as CSSProperties}
    >
      <div className={sharedStyles.identity}>
        <button
          type="button"
          className={sharedStyles.identityTile}
          aria-label="Track color"
          aria-expanded={colorOpen}
          title={trackWork.color ? `Color ${trackWork.color}` : `Auto color ${displayColor}`}
          onClick={() => setColorOpen((open) => !open)}
        >
          <Icon name={instrumentTrack ? 'note' : 'wave'} />
        </button>
        {colorOpen && (
          <div className={styles.colorPalette} role="group" aria-label="Track color">
            {TRACK_COLOR_PALETTE.map((hex) => (
              <button
                key={hex}
                type="button"
                className={styles.colorSwatch}
                aria-label={`Set track color ${hex}`}
                aria-pressed={trackWork.color === hex}
                style={{ '--swatch': hex } as CSSProperties}
                onClick={() => {
                  setColorOpen(false);
                  commit(api.updateTrack(props.track.id, { color: hex }));
                }}
              />
            ))}
            <button
              type="button"
              className={clsx(styles.colorSwatch, styles.colorClear)}
              aria-label="Clear track color"
              onClick={() => {
                setColorOpen(false);
                commit(api.updateTrack(props.track.id, { color: '' }));
              }}
            >
              ×
            </button>
          </div>
        )}
        <div className={sharedStyles.identityBlock}>
          <input
            className={sharedStyles.identityName}
            aria-label="Track name"
            value={name}
            onChange={(event) => setName(event.currentTarget.value)}
            onBlur={() => {
              const next = name.trim();
              if (next && next !== props.track.name) {
                commit(api.updateTrack(props.track.id, { name: next }));
              } else {
                setName(props.track.name);
              }
            }}
          />
          <small>{instrumentTrack ? 'Instrument track' : 'Audio track'}</small>
        </div>
      </div>

      <section className={sharedStyles.section} aria-label="Track mix">
        <div className={sharedStyles.rows}>
          <MixValueField
            label="Volume"
            name="Track gain"
            control={gain}
            range={MIX_GAIN_DB}
            fillOrigin={MIX_GAIN_DB.min}
            format={formatGainDb}
          />
          <MixValueField
            label="Pan"
            name="Track pan"
            control={pan}
            range={MIX_PAN}
            fillOrigin={0}
            format={formatPan}
          />
        </div>
      </section>

      {atComputer && (
        <TrackInputSection
          track={props.track}
          trackWork={trackWork}
          audio={props.audio}
          commit={commit}
        />
      )}

      <section className={sharedStyles.section} aria-label="Track devices">
        <header className={sharedStyles.sectionHeader}>
          <strong>DEVICES</strong>
        </header>
        <button
          type="button"
          className={styles.deviceCard}
          aria-label={`Open Devices: ${deviceSummary.join(', ')}`}
          onClick={props.onOpenDevices}
        >
          <span className={styles.deviceIcon}>
            <Icon name={instrumentTrack ? 'keys' : 'module'} />
          </span>
          <span className={styles.deviceText}>
            <strong>{deviceSummary[0]}</strong>
            {deviceSummary[1] && <small>{deviceSummary[1]}</small>}
          </span>
        </button>
      </section>
      {operationMessage && (
        <div className={sharedStyles.messageSlot}>
          <InlineMessage tone="danger">{operationMessage}</InlineMessage>
        </div>
      )}
    </div>
  );
}

/** Where a Track records from, and whether its input is heard. */
function TrackInputSection({
  track,
  trackWork,
  audio,
  commit,
}: Pick<TrackInspectorProps, 'track' | 'audio'> & {
  trackWork: TrackWork;
  commit: (operation: Promise<ArrangementMutationResult>) => void;
}) {
  const api = useSessionApi();
  return (
    <section className={sharedStyles.section} aria-label="Track input">
      <header className={sharedStyles.sectionHeader}>
        <strong>INPUT</strong>
      </header>
      {track.kind === 'instrument' ? (
        <div className={styles.controlPair}>
          <select
            className={sharedStyles.control}
            aria-label="MIDI input"
            value={trackWork.midiInput.deviceId ?? ''}
            onChange={(event) =>
              commit(
                api.setTrackMidiInput(track.id, {
                  ...trackWork.midiInput,
                  deviceId: event.currentTarget.value || undefined,
                }),
              )
            }
          >
            <option value="">All Inputs</option>
            {audio.midiInputs.map((device) => (
              <option key={device.id} value={device.id}>
                {device.name}
              </option>
            ))}
          </select>
          <select
            className={sharedStyles.control}
            aria-label="MIDI channel"
            value={trackWork.midiInput.channel ?? ''}
            onChange={(event) =>
              commit(
                api.setTrackMidiInput(track.id, {
                  ...trackWork.midiInput,
                  channel: event.currentTarget.value
                    ? Number(event.currentTarget.value)
                    : undefined,
                }),
              )
            }
          >
            <option value="">All Ch</option>
            {Array.from({ length: 16 }, (_, index) => index + 1).map((channel) => (
              <option key={channel} value={channel}>
                Ch {channel}
              </option>
            ))}
          </select>
        </div>
      ) : (
        <div className={sharedStyles.rows}>
          <select
            className={sharedStyles.control}
            aria-label="Audio input"
            value={trackWork.audioInput?.channelIndex ?? ''}
            onChange={(event) =>
              commit(
                api.setTrackAudioInput(
                  track.id,
                  event.currentTarget.value === '' ? null : Number(event.currentTarget.value),
                ),
              )
            }
          >
            <option value="">None</option>
            {audio.inputChannels.map((channel) => (
              <option key={channel.index} value={channel.index}>
                {channel.name}
              </option>
            ))}
            {trackWork.audioInput &&
              !audio.inputChannels.some(
                (channel) => channel.index === trackWork.audioInput?.channelIndex,
              ) && (
                <option value={trackWork.audioInput.channelIndex}>
                  Input {trackWork.audioInput.channelIndex + 1} · Unavailable
                </option>
              )}
          </select>
          <div className={sharedStyles.labeledRow}>
            <span className={sharedStyles.rowLabel}>Monitor</span>
            <div className={sharedStyles.segmented} role="group" aria-label="Monitoring">
              {(['off', 'auto', 'on'] as const).map((monitoring) => (
                <button
                  type="button"
                  key={monitoring}
                  aria-pressed={trackWork.monitoring === monitoring}
                  onClick={() => commit(api.updateTrack(track.id, { monitoring }))}
                >
                  {monitoring === 'off' ? 'Off' : monitoring === 'auto' ? 'Auto' : 'On'}
                </button>
              ))}
            </div>
          </div>
        </div>
      )}
    </section>
  );
}
