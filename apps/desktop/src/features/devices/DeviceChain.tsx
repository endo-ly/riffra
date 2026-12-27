import { Fragment, useState } from 'react';
import type {
  ArrangementMutationResult,
  DeviceId,
  InstrumentLibraryItem,
  PluginEntry,
} from '@/model/generated';
import { NATIVE_EFFECTS } from '@/model/native-effects';
import { Icon } from '@/shared/ui/Icon';
import controls from '@/shared/ui/controls.module.css';
import { useAtComputer, useSessionApi } from '@/session';
import { PluginPicker } from '@/shared/ui/devices/PluginPicker';
import type { DeviceTarget } from '@/model/device-target';
import styles from './Devices.module.css';

interface DeviceChainProps {
  target: DeviceTarget;
  instruments: InstrumentLibraryItem[];
  plugins: PluginEntry[];
  missingDeviceIds: DeviceId[];
  selectedDeviceId: DeviceId | null;
  onSelectDevice: (id: DeviceId) => void;
  commit: (operation: Promise<ArrangementMutationResult>) => void;
  runOperation: (operation: Promise<unknown>) => void;
  onDisableMissingPlugin: (id: DeviceId) => Promise<void>;
  onReplaceMissingPlugin: (id: DeviceId, path: string) => Promise<void>;
  onRescanMissingPlugins: () => Promise<void>;
}

/** Arrow between two stages of the signal flow. */
function FlowArrow() {
  return (
    <span className={styles.flow} aria-hidden="true">
      <Icon name="chevron" />
    </span>
  );
}

export function DeviceChain(props: DeviceChainProps) {
  const { target } = props;
  const api = useSessionApi();
  const atComputer = useAtComputer();
  const { track, owner, effects } = target;
  const [picker, setPicker] = useState<'instrument' | 'effect' | null>(null);
  const [replaceTarget, setReplaceTarget] = useState<{
    id: DeviceId;
    role: 'instrument' | 'effect';
  } | null>(null);
  const devices = [
    ...(track?.instrument ? [{ ...track.instrument, role: 'instrument' as const }] : []),
    ...effects.map((device) => ({ ...device, role: 'effect' as const })),
  ];
  const reorder = (id: DeviceId, direction: number) => {
    const ids = effects.map((device) => device.id);
    const index = ids.indexOf(id);
    const other = ids[index + direction];
    if (index < 0 || other === undefined) return;
    ids[index] = other;
    ids[index + direction] = id;
    props.commit(api.reorderEffects(owner, ids));
  };
  return (
    <>
      {(picker === 'effect' || replaceTarget || (picker === 'instrument' && track)) && (
        <PluginPicker
          plugins={props.plugins}
          allowPlugins={atComputer}
          role={replaceTarget?.role ?? (picker === 'instrument' ? 'instrument' : 'effect')}
          instruments={picker === 'instrument' && !replaceTarget ? props.instruments : undefined}
          onSelectInstrument={
            picker === 'instrument' && track
              ? (id) => {
                  props.commit(api.applyInstrument(track.id, id));
                  setPicker(null);
                }
              : undefined
          }
          nativeEffects={picker === 'effect' && !replaceTarget ? NATIVE_EFFECTS : undefined}
          onSelectNativeEffect={(effectType) => {
            props.commit(api.addEffect(owner, { native: { effectType } }));
            setPicker(null);
          }}
          onSelectPlugin={(plugin) => {
            if (replaceTarget)
              props.runOperation(props.onReplaceMissingPlugin(replaceTarget.id, plugin.path));
            else if (picker === 'instrument' && track)
              props.commit(api.setTrackVst3Instrument(track.id, plugin.path));
            else props.commit(api.addEffect(owner, { pluginPath: plugin.path }));
            setReplaceTarget(null);
            setPicker(null);
          }}
          title={
            replaceTarget
              ? 'Replace Plugin'
              : picker === 'instrument'
                ? 'Choose Instrument'
                : 'Add Effect'
          }
          onClose={() => {
            setReplaceTarget(null);
            setPicker(null);
          }}
        />
      )}
      <div className={styles.chain} aria-label="Channel device chain">
        {track?.kind === 'audio' && <div className={styles.input}>Audio Input →</div>}
        {track?.kind === 'instrument' && !track?.instrument && (
          <>
            <button
              type="button"
              className={styles.addCard}
              onClick={() => setPicker('instrument')}
            >
              <Icon name="keys" />
              Choose Instrument
            </button>
            <FlowArrow />
          </>
        )}
        {devices.map((device, index) => {
          const plugin = device.source.type === 'vst3' ? device.source : null;
          const unavailable = Boolean(
            plugin && (plugin.disabledPlaceholder || props.missingDeviceIds.includes(device.id)),
          );
          const effectIndex = effects.findIndex((effect) => effect.id === device.id);
          const selected = props.selectedDeviceId === device.id;
          return (
            <Fragment key={device.id}>
              {index > 0 && <FlowArrow />}
              <div
                className={styles.card}
                data-selected={selected}
                data-bypassed={device.bypassed}
                data-unavailable={unavailable}
              >
                <span className={styles.cardIcon}>
                  <Icon name={device.role === 'instrument' ? 'keys' : 'module'} />
                </span>
                <span className={styles.cardText}>
                  <button
                    type="button"
                    className={styles.deviceName}
                    aria-pressed={selected}
                    title={device.name}
                    onClick={() => props.onSelectDevice(device.id)}
                  >
                    {device.name}
                  </button>
                  <small>
                    {device.role === 'instrument'
                      ? 'INSTRUMENT'
                      : device.source.type === 'internal'
                        ? 'NATIVE EFFECT'
                        : 'EFFECT'}
                    {device.bypassed && ' · BYPASSED'}
                  </small>
                </span>
                {unavailable ? (
                  <div className={styles.recovery}>
                    <strong>
                      {plugin?.disabledPlaceholder ? 'DISABLED PLACEHOLDER' : 'MISSING PLUGIN'}
                    </strong>
                    {atComputer && (
                      <>
                        <button
                          type="button"
                          className={controls.smallButton}
                          onClick={() => props.runOperation(props.onRescanMissingPlugins())}
                        >
                          Re-scan
                        </button>
                        <button
                          type="button"
                          className={controls.smallButton}
                          onClick={() => setReplaceTarget({ id: device.id, role: device.role })}
                        >
                          Replace
                        </button>
                      </>
                    )}
                    {!plugin?.disabledPlaceholder && (
                      <button
                        type="button"
                        className={controls.smallButton}
                        onClick={() => props.runOperation(props.onDisableMissingPlugin(device.id))}
                      >
                        Disable
                      </button>
                    )}
                  </div>
                ) : null}
                <div className={styles.cardActions}>
                  {!unavailable && (
                    <>
                      {plugin && atComputer && (
                        <button
                          type="button"
                          className={`${controls.smallButton} ${controls.accent}`}
                          disabled={device.bypassed}
                          aria-label={`Open ${device.name} editor`}
                          title={
                            device.bypassed
                              ? 'Unbypass to open plug-in editor'
                              : 'Open plug-in editor'
                          }
                          onClick={() => props.runOperation(api.openPluginEditor(owner, device.id))}
                        >
                          <Icon name="maximize" />
                          UI
                        </button>
                      )}
                      <button
                        type="button"
                        className={controls.bypassButton}
                        aria-pressed={device.bypassed}
                        onClick={() =>
                          props.commit(api.setDeviceBypassed(owner, device.id, !device.bypassed))
                        }
                      >
                        Bypass
                      </button>
                      {device.role === 'instrument' && (
                        <button
                          type="button"
                          className={controls.smallButton}
                          onClick={() => setPicker('instrument')}
                        >
                          Change
                        </button>
                      )}
                    </>
                  )}
                  <span className={styles.cardTools}>
                    {device.role === 'effect' && (
                      <>
                        <button
                          type="button"
                          className={controls.iconButton}
                          aria-label={`Move ${device.name} left`}
                          title="Move left"
                          disabled={effectIndex === 0}
                          onClick={() => reorder(device.id, -1)}
                        >
                          <Icon name="chevron" className={styles.flipped} />
                        </button>
                        <button
                          type="button"
                          className={controls.iconButton}
                          aria-label={`Move ${device.name} right`}
                          title="Move right"
                          disabled={effectIndex + 1 === effects.length}
                          onClick={() => reorder(device.id, 1)}
                        >
                          <Icon name="chevron" />
                        </button>
                      </>
                    )}
                    <button
                      type="button"
                      className={`${controls.iconButton} ${controls.danger}`}
                      aria-label={
                        device.role === 'instrument' ? 'Clear instrument' : `Remove ${device.name}`
                      }
                      title={device.role === 'instrument' ? 'Clear' : 'Remove'}
                      onClick={() => {
                        if (device.role === 'instrument') {
                          if (track) props.commit(api.clearTrackInstrument(track.id));
                        } else {
                          props.commit(api.removeEffect(owner, device.id));
                        }
                      }}
                    >
                      <Icon name="trash" />
                    </button>
                  </span>
                </div>
              </div>
            </Fragment>
          );
        })}
        {devices.length > 0 && <FlowArrow />}
        <button type="button" className={styles.addCard} onClick={() => setPicker('effect')}>
          <Icon name="plus" />
          Add Effect
        </button>
      </div>
    </>
  );
}
