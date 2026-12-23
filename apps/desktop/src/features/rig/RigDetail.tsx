import { useState } from 'react';
import type { Rig, Track } from '@/model/generated';
import { formatGainDb, MIX_GAIN_DB } from '@/model/mix';
import { selectSession, selectWork, useMirror, useSessionActions } from '@/session';
import { Icon } from '@/shared/ui/Icon';
import { InlineMessage } from '@/shared/ui/message/InlineMessage';
import { ValueSlider } from '@/shared/ui/ValueSlider';
import { useRigGain } from './hooks/useRigGain';
import { inputChoices, inputLabel, monitoringTrack, movedEffectIds } from './model/rig';
import { RigEffectRow } from './RigEffectRow';
import { RigNativeParameterEditor } from './RigNativeParameterEditor';
import styles from './RigDetail.module.css';

const NO_TRACKS: readonly Track[] = [];

interface RigDetailProps {
  rig: Rig;
  playing: boolean;
  onPickEffect: () => void;
}

/** One rig's signal path: input, effects in order, then volume. */
export function RigDetail({ rig, playing, onPickEffect }: RigDetailProps) {
  const { rig: rigActions } = useSessionActions();
  const [expandedDeviceId, setExpandedDeviceId] = useState<string | null>(null);
  // A rig outlives the Project, so it is shown while no Project is loaded too.
  const tracks = useMirror((mirror) => selectSession(mirror)?.arrangement.tracks ?? NO_TRACKS);
  const work = useMirror(selectWork);
  const inputs = useMirror((mirror) => mirror.audioStatus.inputChannels);
  const gain = useRigGain(rig.gainDb, (gainDb) => rigActions.update(rig.id, { gainDb }));
  const monitoredBy = playing && work ? monitoringTrack(tracks, work, rig) : undefined;

  return (
    <section className={styles.detail} aria-label={rig.name} data-playing={playing}>
      {monitoredBy && (
        <InlineMessage tone="warning">
          {inputLabel(rig.audioInput.channelIndex)} is also monitored by track &quot;
          {monitoredBy.name}&quot;.
        </InlineMessage>
      )}

      <ol className={styles.path} aria-label="Signal path">
        <li>
          <span className={styles.endpointLabel}>Input</span>
          <select
            className={styles.input}
            aria-label="Rig input"
            value={rig.audioInput.channelIndex}
            onChange={(event) =>
              void rigActions.update(rig.id, { channelIndex: Number(event.currentTarget.value) })
            }
          >
            {inputChoices(
              rig,
              inputs.map((input) => input.index),
            ).map((index) => (
              <option key={index} value={index}>
                {inputLabel(index)}
              </option>
            ))}
          </select>
        </li>
        {rig.effects.map((effect, index) => {
          const parametersOpen =
            effect.source.type === 'internal' && expandedDeviceId === effect.id;
          return (
            <li key={effect.id} className={styles.stage} data-bypassed={effect.bypassed}>
              <RigEffectRow
                effect={effect}
                first={index === 0}
                last={index + 1 === rig.effects.length}
                parametersOpen={parametersOpen}
                onBypass={() =>
                  void rigActions.setEffectBypassed(rig.id, effect.id, !effect.bypassed)
                }
                onOpenEditor={() => void rigActions.openEditor(rig.id, effect.id)}
                onToggleParameters={() =>
                  setExpandedDeviceId((current) => (current === effect.id ? null : effect.id))
                }
                onMove={(offset) =>
                  void rigActions.moveEffect(rig.id, movedEffectIds(rig, index, offset))
                }
                onRemove={() => {
                  if (expandedDeviceId === effect.id) setExpandedDeviceId(null);
                  void rigActions.removeEffect(rig.id, effect.id);
                }}
              />
              {parametersOpen && <RigNativeParameterEditor rigId={rig.id} effect={effect} />}
            </li>
          );
        })}
        <li className={styles.add}>
          <button type="button" className={styles.addEffect} onClick={onPickEffect}>
            <Icon name="plus" /> Add Effect
          </button>
        </li>
        <li>
          <span className={styles.endpointLabel}>Volume</span>
          <ValueSlider
            control={gain}
            range={MIX_GAIN_DB}
            ariaLabel="Rig volume"
            fillOrigin={MIX_GAIN_DB.min}
          />
          <output className={styles.value}>{formatGainDb(gain.value)}</output>
        </li>
      </ol>
    </section>
  );
}
