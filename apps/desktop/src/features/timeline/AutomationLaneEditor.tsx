import { useCallback, useEffect, useMemo, useState } from 'react';
import type {
  AutomationInterpolation,
  AutomationPoint,
  AutomationTarget,
  CreativeSession,
  DeviceParameterInfo,
  EffectOwner,
} from '@/model/generated';
import { useSession, useSessionContext } from '@/session/session-context';
import { errorText } from '@/shared/errors';
import {
  automationDevices,
  automationOptions,
  automationOwner,
  automationTargetKey,
} from '@/model/automation';
import { AutomationLaneView } from './AutomationLaneView';

interface Props {
  session: CreativeSession;
  target: AutomationTarget;
  warnings: readonly string[];
  timelineWidth: number;
  pixelsPerTick: number;
  previewScope: string;
  snapTick: (tick: number, temporaryOff?: boolean) => number;
  onTarget: (target: AutomationTarget) => void;
  onClose: () => void;
  onCommit: (
    target: AutomationTarget,
    interpolation: AutomationInterpolation,
    points: AutomationPoint[],
  ) => void | Promise<unknown>;
  onPreview: (
    target: AutomationTarget,
    value: number | null,
    token: number,
  ) => void | Promise<void>;
}

export function AutomationLaneEditor(props: Props) {
  const { api } = useSessionContext();
  const pluginStateHashes = useSession((state) => state.project.boot?.canonical.pluginStateHashes);
  const displayTick = useSession((state) => state.transport.displayTick);
  const playhead = useSession((state) => state.transport.playhead);
  const ownerCandidate = automationOwner(props.session.arrangement, props.target);
  const ownerKind = ownerCandidate?.kind ?? null;
  const ownerId = ownerCandidate && 'id' in ownerCandidate ? ownerCandidate.id : null;
  const owner = useMemo<EffectOwner | null>(() => {
    if (ownerKind === 'master') return { kind: 'master' };
    return ownerKind && ownerId !== null ? { kind: ownerKind, id: ownerId } : null;
  }, [ownerKind, ownerId]);
  const devices = useMemo(
    () => (owner ? automationDevices(props.session, owner) : []),
    [props.session, owner],
  );
  const available = useMemo(
    // A bypassed VST3 holds no plug-in instance, so its parameters cannot be
    // listed until it is unbypassed. Native effects answer from the catalog.
    () =>
      devices.filter(
        (device) =>
          device.source.type === 'internal' ||
          (!device.bypassed && !device.source.disabledPlaceholder),
      ),
    [devices],
  );
  // A parameter list only changes with a device's identity or committed values.
  const parameterKey = JSON.stringify(
    available.map((device) =>
      device.source.type === 'vst3'
        ? [
            device.id,
            device.source.path,
            device.source.parameterValues,
            pluginStateHashes?.[device.id],
          ]
        : [device.id, device.source.effectType, device.source.params],
    ),
  );
  const [parameters, setParameters] = useState<Record<string, DeviceParameterInfo[]>>({});
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    let disposed = false;
    setParameters({});
    setError(null);
    if (!owner) return;
    const deviceIds = (JSON.parse(parameterKey) as [string, ...unknown[]][]).map(([id]) => id);
    void Promise.allSettled(
      deviceIds.map(async (id) => [id, await api.listDeviceParameters(owner, id)] as const),
    ).then((results) => {
      if (disposed) return;
      const entries: [string, DeviceParameterInfo[]][] = [];
      for (const result of results) {
        if (result.status === 'fulfilled') entries.push([result.value[0], result.value[1]]);
        else setError(errorText(result.reason));
      }
      setParameters(Object.fromEntries(entries));
    });
    return () => {
      disposed = true;
    };
  }, [owner, parameterKey, props.session.sessionId, api]);
  const deviceId = props.target.kind === 'deviceParameter' ? props.target.deviceId : undefined;
  const parameterId =
    props.target.kind === 'deviceParameter' ? props.target.parameterId : undefined;
  const parameterIndex =
    deviceId && parameterId
      ? (parameters[deviceId] ?? []).find((parameter) => parameter.parameterId === parameterId)
          ?.index
      : undefined;
  const formatValue = useCallback(
    (value: number) => {
      if (!owner || !deviceId || parameterIndex === undefined)
        return Promise.resolve(value.toFixed(3));
      return api.formatDeviceParameterValue(owner, deviceId, parameterIndex, value);
    },
    [api, owner, deviceId, parameterIndex],
  );
  if (!owner) return null;
  const options = automationOptions(props.session, owner, parameters);
  const key = automationTargetKey(props.target);
  let selected = options.find((option) => automationTargetKey(option.target) === key);
  if (!selected && props.target.kind === 'deviceParameter') {
    selected = {
      target: props.target,
      name: `${props.target.deviceId} · ${props.target.parameterId}`,
      staticValue: undefined,
      min: 0,
      max: 1,
      unit: 'normalized',
    };
    options.push(selected);
  }
  if (!selected) return null;
  const lane = props.session.arrangement.automationLanes.find(
    (lane) => automationTargetKey(lane.target) === key,
  );
  return (
    <AutomationLaneView
      timebase={props.session.arrangement.timebase}
      key={key}
      option={selected}
      options={options}
      lane={lane}
      error={
        props.target.kind === 'deviceParameter'
          ? (props.warnings.find(
              (warning) =>
                props.target.kind === 'deviceParameter' &&
                warning.startsWith(`${props.target.deviceId}/${props.target.parameterId}:`),
            ) ?? error)
          : error
      }
      timelineWidth={props.timelineWidth}
      pixelsPerTick={props.pixelsPerTick}
      playheadTick={displayTick}
      playheadTickRef={playhead}
      previewScope={props.previewScope}
      snapTick={props.snapTick}
      onTarget={props.onTarget}
      onClose={props.onClose}
      onPreview={(value, token) => props.onPreview(props.target, value, token)}
      formatValue={props.target.kind === 'deviceParameter' ? formatValue : undefined}
      onCommit={(points, interpolation) => props.onCommit(props.target, interpolation, points)}
    />
  );
}
