import {
  useCallback,
  useMemo,
  type CSSProperties,
  type KeyboardEvent,
  type ReactNode,
} from 'react';
import type {
  AutomationLane,
  CanonicalState,
  DeviceParameterInfo,
  EffectOwner,
  ProjectTimebase,
} from '@/model/generated';
import { automationValueAt, effectDevice } from '@/model/automation';
import { useSession, useSessionContext } from '@/session/session-context';
import { usePreviewedValue } from '@/session/hooks/usePreviewedValue';
import { useAutomationValueDisplay } from '@/shared/hooks/useAutomationValueDisplay';
import { Icon } from '@/shared/ui/Icon';
import controls from '@/shared/ui/controls.module.css';
import styles from './Devices.module.css';

interface NativeParameter extends DeviceParameterInfo {
  parameterId: string;
}

const ADJUSTMENT_KEYS = new Set([
  'ArrowLeft',
  'ArrowRight',
  'ArrowUp',
  'ArrowDown',
  'Home',
  'End',
  'PageUp',
  'PageDown',
]);

function isAddressable(parameter: DeviceParameterInfo): parameter is NativeParameter {
  return parameter.parameterId !== null;
}

type ParameterKind = 'toggle' | 'choice' | 'continuous';

function parameterKind(parameter: DeviceParameterInfo): ParameterKind {
  if (parameter.unit === 'bool' || typeof parameter.nativeValue === 'boolean') return 'toggle';
  return parameter.choices.length >= 2 ? 'choice' : 'continuous';
}

/** Rounding applied to slider positions before preview and commit. */
function roundPhysical(value: number): number {
  return Number(value.toFixed(3));
}

function formatPhysical(value: number): string {
  return String(Number(value.toFixed(2)));
}

/** The Host formats native parameter text with its catalog unit already. */
function displayReadout(parameter: DeviceParameterInfo): string {
  return parameter.displayValue;
}

/** Units the Host writes against the number instead of after a space. */
const ATTACHED_UNITS = new Set(['%', ':1', '°']);

/** Physical value of an in-progress drag; the unit comes from the catalog. */
function draftReadout(value: number, label: string): string {
  const number = formatPhysical(value);
  if (!label) return number;
  return ATTACHED_UNITS.has(label) ? `${number}${label}` : `${number} ${label}`;
}

/**
 * Projection value of one parameter in the execution graph: numbers keep their
 * physical value, booleans become 0 or 1, and a discrete label becomes its
 * index, which the normalized value identifies.
 */
function projectionValue(parameter: DeviceParameterInfo): number | undefined {
  const value = parameter.nativeValue;
  if (typeof value === 'number') return value;
  if (typeof value === 'boolean') return value ? 1 : 0;
  if (typeof value === 'string') {
    const count = parameter.choices.length;
    return count >= 2 ? Math.round(parameter.value * (count - 1)) : undefined;
  }
  return undefined;
}

/**
 * The preview array with the changed parameter left for the caller.
 *
 * The Sidecar reads physical values in catalog index order, so every parameter
 * of the effect contributes an entry.
 */
function projectionTemplate(
  parameters: readonly DeviceParameterInfo[],
  changedId: string,
): { values: number[]; changedIndex: number } | undefined {
  const values: number[] = [];
  let changedIndex = -1;
  for (const parameter of parameters) {
    if (parameter.parameterId === changedId) {
      changedIndex = values.length;
      values.push(0);
      continue;
    }
    const projection = projectionValue(parameter);
    if (projection === undefined) return undefined;
    values.push(projection);
  }
  return changedIndex < 0 ? undefined : { values, changedIndex };
}

/** Automation lanes of one device keyed by stable parameter ID. */
function useAutomationLanes(lanes: readonly AutomationLane[], deviceId: string) {
  return useMemo(() => {
    const byParameter = new Map<string, AutomationLane>();
    for (const lane of lanes) {
      if (lane.target.kind !== 'deviceParameter' || lane.target.deviceId !== deviceId) continue;
      byParameter.set(lane.target.parameterId, lane);
    }
    return byParameter;
  }, [lanes, deviceId]);
}

interface AutomationReadout {
  automated: boolean;
  value?: number;
  display: string | null;
}

/** The lane value at the playhead, formatted by the Host. */
function useAutomationReadout(
  parameter: DeviceParameterInfo,
  lane: AutomationLane | undefined,
  timebase: ProjectTimebase,
  normalizedValue: number,
  owner: EffectOwner,
  deviceId: string,
): AutomationReadout {
  const { api } = useSessionContext();
  const currentTick = useSession((state) => (lane ? state.transport.displayTick : 0));
  const value = lane
    ? automationValueAt(lane.points, lane.interpolation, currentTick, normalizedValue, timebase)
    : undefined;
  const ownerKind = owner.kind;
  const ownerId = 'id' in owner ? owner.id : null;
  const formatterOwner = useMemo<EffectOwner>(() => {
    if (ownerKind === 'master') return { kind: 'master' };
    return { kind: ownerKind, id: ownerId! };
  }, [ownerKind, ownerId]);
  const format = useCallback(
    (normalized: number) =>
      api.formatDeviceParameterValue(formatterOwner, deviceId, parameter.index, normalized),
    [api, formatterOwner, deviceId, parameter.index],
  );
  const display = useAutomationValueDisplay(value, format);
  return { automated: Boolean(lane), value, display };
}

interface ParameterRowProps {
  parameter: DeviceParameterInfo;
  automated: boolean;
  disabled: boolean;
  readout: string;
  automationValue?: number;
  automationDisplay?: string | null;
  onOpenAutomation: () => void;
  onReset: () => void;
  children: ReactNode;
}

function ParameterRow(props: ParameterRowProps) {
  const name = props.parameter.name || `Parameter ${props.parameter.index}`;
  return (
    <div className={styles.parameter} data-automated={props.automated}>
      <label htmlFor={`native-parameter-${props.parameter.index}`} title={name}>
        {name} {props.automated ? '· AUTO' : ''}
      </label>
      {props.children}
      <span className={styles.parameterValue}>
        <output title={name}>{props.readout}</output>
        {props.automationValue !== undefined && (
          <output aria-label={`${name} current automation value`}>
            Automation: {props.automationDisplay ?? props.automationValue.toFixed(3)}
          </output>
        )}
      </span>
      <span className={styles.parameterTools}>
        {props.parameter.automatable && props.parameter.parameterId && (
          <button
            type="button"
            className={controls.iconButton}
            aria-label={`Open ${name} automation`}
            title="Open automation"
            onClick={props.onOpenAutomation}
          >
            <Icon name="curve" />
          </button>
        )}
        <button
          type="button"
          className={controls.iconButton}
          disabled={props.disabled}
          aria-label={`Reset ${name}`}
          title="Reset to default"
          onClick={props.onReset}
        >
          <Icon name="undo" />
        </button>
      </span>
    </div>
  );
}

interface ParameterControlProps {
  parameter: NativeParameter;
  owner: EffectOwner;
  deviceId: string;
  orderedParameters: readonly DeviceParameterInfo[];
  lane?: AutomationLane;
  timebase: ProjectTimebase;
  disabled: boolean;
  onError: (message: string) => void;
  onOpenAutomation: () => void;
  /** Commits one normalized value through the device's indexed parameter command. */
  onCommit: (parameter: DeviceParameterInfo, normalizedValue: number) => void;
}

function ContinuousParameter(props: ParameterControlProps) {
  const { api } = useSessionContext();
  const { parameter } = props;
  const sessionId = useSession((state) => state.project.boot?.canonical.session.sessionId ?? '');
  const canonical = typeof parameter.nativeValue === 'number' ? parameter.nativeValue : undefined;
  const min = parameter.min ?? 0;
  const max = parameter.max ?? 1;
  const committed = canonical ?? min;
  const automation = useAutomationReadout(
    parameter,
    props.lane,
    props.timebase,
    parameter.value,
    props.owner,
    props.deviceId,
  );
  const read = useCallback(
    (state: CanonicalState) => {
      const device = effectDevice(state.session.arrangement, props.owner, props.deviceId);
      if (device?.source.type !== 'internal') return undefined;
      const value = device.source.params[parameter.parameterId];
      // An omitted parameter keeps the catalog default, which the Host reports
      // as its effective value in `nativeValue`.
      return typeof value === 'number' ? value : committed;
    },
    [props.owner, props.deviceId, parameter.parameterId, committed],
  );
  const template = useMemo(
    () => projectionTemplate(props.orderedParameters, parameter.parameterId),
    [props.orderedParameters, parameter.parameterId],
  );
  const preview = useMemo(
    () =>
      template
        ? (value: number) =>
            api.previewNativeEffectParams(
              props.owner,
              props.deviceId,
              template.values.map((entry, index) =>
                index === template.changedIndex ? value : entry,
              ),
            )
        : undefined,
    [api, props.owner, props.deviceId, template],
  );
  const submit = useCallback(
    (value: number) =>
      api.setNativeEffectParams(props.owner, props.deviceId, {
        [parameter.parameterId]: roundPhysical(value),
      }),
    [api, props.owner, props.deviceId, parameter.parameterId],
  );
  const control = usePreviewedValue({
    value: committed,
    sessionId,
    target: `nativeEffect:${props.deviceId}:${parameter.parameterId}`,
    read,
    submit,
    preview,
    disabled: props.disabled || canonical === undefined,
    onError: props.onError,
  });
  const dirty = control.value !== committed;
  const percent = max > min ? ((control.value - min) / (max - min)) * 100 : 0;
  return (
    <ParameterRow
      parameter={parameter}
      automated={automation.automated}
      disabled={props.disabled}
      readout={dirty ? draftReadout(control.value, parameter.label) : displayReadout(parameter)}
      automationValue={automation.value}
      automationDisplay={automation.display}
      onOpenAutomation={props.onOpenAutomation}
      onReset={() => props.onCommit(parameter, parameter.defaultValue)}
    >
      <input
        className={controls.fillSlider}
        style={
          {
            '--fill-start': '0%',
            '--fill-end': `${percent}%`,
          } as CSSProperties
        }
        id={`native-parameter-${parameter.index}`}
        type="range"
        min={min}
        max={max}
        step="any"
        value={control.value}
        disabled={props.disabled || canonical === undefined}
        onPointerDown={control.begin}
        onChange={(event) => control.change(roundPhysical(Number(event.currentTarget.value)))}
        onPointerUp={(event) =>
          void control.commit(roundPhysical(Number(event.currentTarget.value)))
        }
        onPointerCancel={control.cancel}
        onKeyDown={(event: KeyboardEvent<HTMLInputElement>) => {
          if (event.key === 'Escape') {
            event.preventDefault();
            event.stopPropagation();
            control.cancel();
          } else if (ADJUSTMENT_KEYS.has(event.key)) {
            control.begin();
          }
        }}
        onKeyUp={(event) => {
          if (ADJUSTMENT_KEYS.has(event.key))
            void control.commit(roundPhysical(Number(event.currentTarget.value)));
        }}
        onBlur={(event) => {
          if (dirty) void control.commit(roundPhysical(Number(event.currentTarget.value)));
        }}
      />
    </ParameterRow>
  );
}

function DiscreteParameter(props: ParameterControlProps) {
  const { parameter } = props;
  const automation = useAutomationReadout(
    parameter,
    props.lane,
    props.timebase,
    parameter.value,
    props.owner,
    props.deviceId,
  );
  const enabled =
    typeof parameter.nativeValue === 'boolean' ? parameter.nativeValue : parameter.value >= 0.5;
  const choiceIndex = parameter.choices.reduce(
    (closest, choice, index, choices) =>
      Math.abs(choice.value - parameter.value) < Math.abs(choices[closest].value - parameter.value)
        ? index
        : closest,
    0,
  );
  return (
    <ParameterRow
      parameter={parameter}
      automated={automation.automated}
      disabled={props.disabled}
      readout={displayReadout(parameter)}
      automationValue={automation.value}
      automationDisplay={automation.display}
      onOpenAutomation={props.onOpenAutomation}
      onReset={() => props.onCommit(parameter, parameter.defaultValue)}
    >
      {parameterKind(parameter) === 'choice' ? (
        <select
          className={controls.control}
          id={`native-parameter-${parameter.index}`}
          value={choiceIndex}
          disabled={props.disabled}
          onChange={(event) => {
            const choice = parameter.choices[Number(event.currentTarget.value)];
            props.onCommit(parameter, choice.value);
          }}
        >
          {parameter.choices.map((choice, index) => (
            <option key={index} value={index}>
              {choice.displayValue}
            </option>
          ))}
        </select>
      ) : (
        <input
          className={controls.switch}
          id={`native-parameter-${parameter.index}`}
          type="checkbox"
          role="switch"
          checked={enabled}
          disabled={props.disabled}
          onChange={(event) => props.onCommit(parameter, event.currentTarget.checked ? 1 : 0)}
        />
      )}
    </ParameterRow>
  );
}

interface NativeParameterListProps {
  parameters: readonly DeviceParameterInfo[];
  owner: EffectOwner;
  deviceId: string;
  automationLanes: readonly AutomationLane[];
  timebase: ProjectTimebase;
  disabled: boolean;
  onError: (message: string) => void;
  onOpenAutomation: (parameter: DeviceParameterInfo) => void;
  /** Commits one normalized value through the device's indexed parameter command. */
  onCommit: (parameter: DeviceParameterInfo, normalizedValue: number) => void;
}

/** The catalog parameters of one native effect, one row per parameter. */
export function NativeParameterList(props: NativeParameterListProps) {
  const orderedParameters = useMemo(
    () => [...props.parameters].sort((left, right) => left.index - right.index),
    [props.parameters],
  );
  const lanes = useAutomationLanes(props.automationLanes, props.deviceId);
  const addressable = useMemo(() => orderedParameters.filter(isAddressable), [orderedParameters]);
  if (addressable.length === 0) return null;
  return (
    <div className={styles.parameters} role="group" aria-label="Parameters">
      {addressable.map((parameter) => {
        const shared: ParameterControlProps = {
          parameter,
          owner: props.owner,
          deviceId: props.deviceId,
          orderedParameters,
          lane: lanes.get(parameter.parameterId),
          timebase: props.timebase,
          disabled: props.disabled,
          onError: props.onError,
          onOpenAutomation: () => props.onOpenAutomation(parameter),
          onCommit: props.onCommit,
        };
        return parameterKind(parameter) === 'continuous' ? (
          <ContinuousParameter key={parameter.index} {...shared} />
        ) : (
          <DiscreteParameter key={parameter.index} {...shared} />
        );
      })}
    </div>
  );
}
