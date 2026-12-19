import { useCallback, useMemo, useState } from 'react';
import type {
  Arrangement,
  ArrangementMutationResult,
  AutomationLane,
  DeviceParameterInfo,
  EffectOwner,
  PluginEntry,
  ProjectTimebase,
} from '@/model/generated';
import { Icon } from '@/shared/ui/Icon';
import controls from '@/shared/ui/controls.module.css';
import { useSession, useSessionContext } from '@/session/session-context';
import { useDeviceDetails } from '@/features/devices/hooks/useDeviceDetails';
import { DeviceSidechainEditor } from './DeviceSidechainEditor';
import { HostingOptionsEditor } from './HostingOptionsEditor';
import { automationValueAt } from '@/model/automation';
import { useAutomationValueDisplay } from '@/shared/hooks/useAutomationValueDisplay';
import styles from './Devices.module.css';
import { InlineMessage } from '@/shared/ui/message/InlineMessage';
import { ValueSlider } from '@/shared/ui/ValueSlider';
import { usePreviewedValue } from '@/session/hooks/usePreviewedValue';

interface DeviceParameterEditorProps {
  owner: EffectOwner;
  deviceId: string;
  pluginPath: string;
  stateHash?: string;
  pluginEntry?: PluginEntry;
  parameterValues: number[];
  automationLanes: AutomationLane[];
  onOpenAutomation: (parameter: DeviceParameterInfo) => void;
  arrangement: Arrangement;
  isInstrument: boolean;
  commit: (operation: Promise<ArrangementMutationResult>) => void;
  onOpenSidechainAutomation: (sidechainSendId: string) => void;
}

function ParameterControl({
  parameter,
  owner,
  deviceId,
  canonicalValue,
  disabled,
  onCommit,
  onOpenAutomation,
  automationLane,
  timebase,
}: {
  parameter: DeviceParameterInfo;
  owner: EffectOwner;
  deviceId: string;
  canonicalValue: number;
  disabled: boolean;
  onCommit: (value: number) => Promise<boolean>;
  onOpenAutomation: () => void;
  automationLane?: AutomationLane;
  timebase: ProjectTimebase;
}) {
  const { api } = useSessionContext();
  const currentTick = useSession((state) => (automationLane ? state.transport.displayTick : 0));
  const automated = Boolean(automationLane);
  const automationValue = automationLane
    ? automationValueAt(
        automationLane.points,
        automationLane.interpolation,
        currentTick,
        canonicalValue,
        timebase,
      )
    : undefined;

  const sessionId = useSession((state) => state.project.boot?.canonical.session.sessionId ?? '');
  const ownerKind = owner.kind;
  const ownerId = 'id' in owner ? owner.id : null;
  const formatterOwner = useMemo<EffectOwner>(() => {
    if (ownerKind === 'master') return { kind: 'master' };
    return { kind: ownerKind, id: ownerId! };
  }, [ownerKind, ownerId]);
  const formatAutomationValue = useCallback(
    (value: number) =>
      api.formatDeviceParameterValue(formatterOwner, deviceId, parameter.index, value),
    [api, formatterOwner, deviceId, parameter.index],
  );
  const automationDisplay = useAutomationValueDisplay(automationValue, formatAutomationValue);
  const preview = useMemo(
    () =>
      parameter.choices.length >= 2
        ? undefined
        : (value: number) => api.previewDeviceParameter(owner, deviceId, parameter.index, value),
    [api, owner, deviceId, parameter.index, parameter.choices.length],
  );
  const control = usePreviewedValue({
    value: canonicalValue,
    sessionId,
    target: `deviceParameter:${deviceId}:${parameter.index}`,
    disabled,
    commitValue: onCommit,
    preview,
    onError: () => undefined,
  });
  const name = parameter.name || `Parameter ${parameter.index}`;
  const choiceIndex = parameter.choices.reduce(
    (closest, choice, index, choices) =>
      Math.abs(choice.value - control.value) < Math.abs(choices[closest].value - control.value)
        ? index
        : closest,
    0,
  );
  return (
    <div className={styles.parameter} data-automated={automated}>
      <label htmlFor={`parameter-${parameter.index}`} title={name}>
        {name} {automated ? '· AUTO' : ''}
      </label>
      {parameter.choices.length >= 2 ? (
        <select
          className={controls.control}
          id={`parameter-${parameter.index}`}
          disabled={disabled}
          value={choiceIndex}
          onChange={(event) => {
            const value = parameter.choices[Number(event.currentTarget.value)].value;
            control.begin();
            control.change(value);
            void control.commit(value);
          }}
        >
          {parameter.choices.map((choice, index) => (
            <option key={index} value={index}>
              {choice.displayValue}
            </option>
          ))}
        </select>
      ) : (
        <ValueSlider
          control={control}
          id={`parameter-${parameter.index}`}
          ariaLabel={name}
          range={{
            min: 0,
            max: 1,
            step:
              parameter.discrete && parameter.stepCount >= 2
                ? 1 / (parameter.stepCount - 1)
                : 0.001,
            defaultValue: parameter.defaultValue,
          }}
          fillOrigin={0}
          disabled={disabled}
        />
      )}
      <span className={styles.parameterValue}>
        <output title={`${canonicalValue.toFixed(3)} normalized`}>
          {parameter.displayValue
            ? `${parameter.displayValue}${parameter.label ? ` ${parameter.label}` : ''}`
            : canonicalValue.toFixed(3)}
        </output>
        {automationValue !== undefined && (
          <output aria-label={`${name} current automation value`}>
            Automation: {automationDisplay ?? automationValue.toFixed(3)}
            {parameter.label && ` ${parameter.label}`}
          </output>
        )}
      </span>
      <span className={styles.parameterTools}>
        {parameter.automatable && parameter.parameterId && (
          <button
            type="button"
            className={controls.iconButton}
            onClick={onOpenAutomation}
            aria-label={`Open ${name} automation`}
            title="Open automation"
          >
            <Icon name="curve" />
          </button>
        )}
        <button
          type="button"
          className={controls.iconButton}
          disabled={disabled}
          aria-label={`Reset ${name}`}
          title="Reset to default"
          onClick={() => {
            control.begin();
            control.change(parameter.defaultValue);
            void control.commit(parameter.defaultValue);
          }}
        >
          <Icon name="undo" />
        </button>
      </span>
    </div>
  );
}

export function DeviceParameterEditor(props: DeviceParameterEditorProps) {
  const { api } = useSessionContext();
  const playing = useSession((state) => state.transport.status?.state === 'playing');
  const { automationLanesByParameter, deviceAutomated } = useMemo(() => {
    const automationLanesByParameter = new Map<string, AutomationLane>();
    let deviceAutomated = false;
    for (const lane of props.automationLanes) {
      if (lane.target.kind !== 'deviceParameter' || lane.target.deviceId !== props.deviceId)
        continue;
      deviceAutomated = true;
      automationLanesByParameter.set(lane.target.parameterId, lane);
    }
    return { automationLanesByParameter, deviceAutomated };
  }, [props.automationLanes, props.deviceId]);
  const automationReadActive = playing && deviceAutomated;
  const { details, loading, error, saving, mutate } = useDeviceDetails(
    props.owner,
    props.deviceId,
    props.pluginPath,
    props.parameterValues,
    props.stateHash,
  );
  const [filter, setFilter] = useState('');
  const normalizedFilter = filter.trim().toLowerCase();
  const visibleParameters = details
    ? normalizedFilter
      ? details.parameters.filter((parameter) =>
          (parameter.name || `Parameter ${parameter.index}`)
            .toLowerCase()
            .includes(normalizedFilter),
        )
      : details.parameters
    : [];
  return (
    <section
      className={styles.details}
      aria-label="Device parameters"
      aria-busy={loading || saving}
    >
      {loading && (
        <p className={styles.notice} role="status">
          Loading device…
        </p>
      )}
      {automationReadActive && (
        <InlineMessage tone="info">
          Automation Read is active. Stop playback to edit device state.
        </InlineMessage>
      )}
      {error && <InlineMessage tone="danger">{error}</InlineMessage>}
      {details && (
        <>
          <header className={styles.detailsHeader}>
            <strong>{details.inspection.name}</strong>
            {details.parameters.length > 8 && (
              <input
                type="search"
                className={`${controls.control} ${styles.paramFilter}`}
                aria-label="Filter parameters"
                placeholder="Filter parameters…"
                value={filter}
                onChange={(event) => setFilter(event.currentTarget.value)}
              />
            )}
            {details.inspection.capabilities.presets && (
              <label className={styles.preset}>
                <span>Preset</span>
                <select
                  className={controls.control}
                  aria-label="Preset"
                  value={details.currentPreset?.index ?? ''}
                  disabled={loading || saving || automationReadActive}
                  onChange={(event) => {
                    const index = Number(event.currentTarget.value);
                    void mutate(
                      () => api.setPluginPreset(props.owner, props.deviceId, index),
                      true,
                    );
                  }}
                >
                  <option value="" disabled>
                    No current preset
                  </option>
                  {details.presets.map((preset) => (
                    <option key={preset.index} value={preset.index}>
                      {preset.name}
                    </option>
                  ))}
                </select>
              </label>
            )}
          </header>
          {props.isInstrument && props.pluginEntry && (
            <HostingOptionsEditor plugin={props.pluginEntry} />
          )}
          <DeviceSidechainEditor
            arrangement={props.arrangement}
            owner={props.owner}
            deviceId={props.deviceId}
            capabilities={details.inspection.capabilities.sidechain}
            isInstrument={props.isInstrument}
            commit={props.commit}
            onOpenAutomation={props.onOpenSidechainAutomation}
          />
          {visibleParameters.length > 0 && (
            <div className={styles.parameters} role="group" aria-label="Parameters">
              {visibleParameters.map((parameter) => {
                const lane = parameter.parameterId
                  ? automationLanesByParameter.get(parameter.parameterId)
                  : undefined;
                const staticValue = props.parameterValues[parameter.index] ?? parameter.value;
                return (
                  <ParameterControl
                    key={parameter.index}
                    owner={props.owner}
                    deviceId={props.deviceId}
                    automationLane={lane}
                    timebase={props.arrangement.timebase}
                    onOpenAutomation={() => props.onOpenAutomation(parameter)}
                    parameter={parameter}
                    canonicalValue={staticValue}
                    disabled={loading || saving || automationReadActive}
                    onCommit={(value) =>
                      mutate(() =>
                        api.setDeviceParameter(props.owner, props.deviceId, parameter.index, value),
                      )
                    }
                  />
                );
              })}
            </div>
          )}
        </>
      )}
    </section>
  );
}
