import { useMemo, useState } from 'react';
import type {
  DeviceParameterInfo,
  EffectDevice,
  InternalEffectType,
  InternalParamValue,
} from '@/model/generated';
import { errorText } from '@/shared/errors';
import { useSession, useSessionContext } from '@/session/session-context';
import { useSessionRead } from '@/session/hooks/useSessionRead';
import { usePreviewedValue } from '@/session/hooks/usePreviewedValue';
import { ValueSlider } from '@/shared/ui/ValueSlider';
import controls from '@/shared/ui/controls.module.css';
import { InlineMessage } from '@/shared/ui/message/InlineMessage';
import { NativeEffectModeSelect } from '@/features/devices/NativeEffectModeSelect';
import deviceStyles from '@/features/devices/Devices.module.css';

interface RigNativeParameterEditorProps {
  rigId: string;
  effect: EffectDevice;
}

interface RigParameterSliderProps {
  rigId: string;
  deviceId: string;
  parameter: DeviceParameterInfo & { parameterId: string };
  onCommit: (value: number) => Promise<boolean>;
}

function RigParameterSlider({ rigId, deviceId, parameter, onCommit }: RigParameterSliderProps) {
  const sessionId = useSession((state) => state.project.boot?.canonical.session.sessionId ?? '');
  const min = parameter.min ?? 0;
  const max = parameter.max ?? 1;
  const committed = typeof parameter.nativeValue === 'number' ? parameter.nativeValue : min;
  const name = parameter.name || `Parameter ${parameter.index}`;
  const inputId = `rig-parameter-${deviceId}-${parameter.index}`;
  const control = usePreviewedValue({
    value: committed,
    sessionId,
    target: `rigEffect:${rigId}:${deviceId}:${parameter.parameterId}`,
    commitValue: onCommit,
  });
  return (
    <div className={deviceStyles.parameter}>
      <label htmlFor={inputId} title={name}>
        {name}
      </label>
      <ValueSlider
        control={control}
        id={inputId}
        ariaLabel={name}
        range={{ min, max, step: 0.001, defaultValue: committed }}
        fillOrigin={min}
      />
      <span className={deviceStyles.parameterValue}>
        <output title={name}>{parameter.displayValue}</output>
      </span>
    </div>
  );
}

/** Catalog-driven parameter controls for one native effect inside a Rig. */
export function RigNativeParameterEditor({ rigId, effect }: RigNativeParameterEditorProps) {
  const { api } = useSessionContext();
  const rigStore = useSession((state) => state.rig);
  const [error, setError] = useState<string | null>(null);
  const effectType = effect.source.type === 'internal' ? effect.source.effectType : undefined;
  const paramsKey =
    effect.source.type === 'internal'
      ? JSON.stringify([effect.source.effectType, effect.source.params])
      : '';
  const request = useMemo(
    () => ({
      key: `rig-effect-parameters:${rigId}:${effect.id}`,
      inputs: [paramsKey],
      load: () => api.listRigEffectParameters(rigId, effect.id),
    }),
    [api, rigId, effect.id, paramsKey],
  );
  const { data } = useSessionRead(request);
  const parameters = data ?? [];

  const commitParams = async (
    params: Record<string, InternalParamValue>,
    nextEffectType?: InternalEffectType,
  ) => {
    setError(null);
    try {
      await rigStore.setNativeEffectParams(rigId, effect.id, params, nextEffectType);
    } catch (cause) {
      setError(errorText(cause));
    }
  };

  const commitParameter = async (parameterId: string, value: number) => {
    setError(null);
    try {
      await rigStore.setNativeEffectParams(rigId, effect.id, { [parameterId]: value });
      return true;
    } catch (cause) {
      setError(errorText(cause));
      return false;
    }
  };

  return (
    <div aria-label={`${effect.name} parameters`}>
      <div className={deviceStyles.detailsHeader}>
        {effectType && (
          <NativeEffectModeSelect
            effectType={effectType}
            onChange={(next) => void commitParams({}, next)}
          />
        )}
      </div>
      {error && <InlineMessage tone="danger">{error}</InlineMessage>}
      <div className={deviceStyles.parameters}>
        {parameters.map((parameter) => {
          if (!parameter.parameterId) return null;
          const id = parameter.parameterId;
          const name = parameter.name || `Parameter ${parameter.index}`;
          const inputId = `rig-parameter-${effect.id}-${parameter.index}`;
          const isToggle = parameter.unit === 'bool' || typeof parameter.nativeValue === 'boolean';
          const isChoice = !isToggle && parameter.choices.length >= 2;

          if (isToggle) {
            const checked =
              typeof parameter.nativeValue === 'boolean'
                ? parameter.nativeValue
                : parameter.value >= 0.5;
            return (
              <div key={id} className={deviceStyles.parameter}>
                <label htmlFor={inputId} title={name}>
                  {name}
                </label>
                <input
                  className={controls.switch}
                  id={inputId}
                  type="checkbox"
                  role="switch"
                  checked={checked}
                  onChange={(event) => void commitParams({ [id]: event.currentTarget.checked })}
                />
                <span className={deviceStyles.parameterValue}>
                  <output title={name}>{parameter.displayValue}</output>
                </span>
              </div>
            );
          }

          if (isChoice) {
            const currentLabel =
              typeof parameter.nativeValue === 'string'
                ? parameter.nativeValue
                : (parameter.choices[0]?.displayValue ?? '');
            return (
              <div key={id} className={deviceStyles.parameter}>
                <label htmlFor={inputId} title={name}>
                  {name}
                </label>
                <select
                  className={controls.control}
                  id={inputId}
                  value={currentLabel}
                  onChange={(event) => void commitParams({ [id]: event.currentTarget.value })}
                >
                  {parameter.choices.map((choice) => (
                    <option key={choice.displayValue} value={choice.displayValue}>
                      {choice.displayValue}
                    </option>
                  ))}
                </select>
                <span className={deviceStyles.parameterValue}>
                  <output title={name}>{parameter.displayValue}</output>
                </span>
              </div>
            );
          }

          return (
            <RigParameterSlider
              key={id}
              rigId={rigId}
              deviceId={effect.id}
              parameter={{ ...parameter, parameterId: id }}
              onCommit={(value) => commitParameter(id, value)}
            />
          );
        })}
      </div>
    </div>
  );
}
