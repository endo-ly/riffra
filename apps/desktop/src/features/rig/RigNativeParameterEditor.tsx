import { useEffect, useState, type CSSProperties } from 'react';
import type { DeviceParameterInfo, EffectDevice, InternalParamValue } from '@/model/generated';
import { useSession, useSessionContext } from '@/session/session-context';
import controls from '@/shared/ui/controls.module.css';
import deviceStyles from '@/features/devices/Devices.module.css';

interface RigNativeParameterEditorProps {
  rigId: string;
  effect: EffectDevice;
}

/** Catalog-driven parameter controls for one native effect inside a Rig. */
export function RigNativeParameterEditor({ rigId, effect }: RigNativeParameterEditorProps) {
  const { api } = useSessionContext();
  const rigStore = useSession((state) => state.rig);
  const [parameters, setParameters] = useState<DeviceParameterInfo[]>([]);
  const paramsKey =
    effect.source.type === 'internal'
      ? JSON.stringify([effect.source.effectType, effect.source.params])
      : '';

  useEffect(() => {
    let disposed = false;
    void api
      .listRigEffectParameters(rigId, effect.id)
      .then((list) => {
        if (!disposed) setParameters(list);
      })
      .catch(() => {
        if (!disposed) setParameters([]);
      });
    return () => {
      disposed = true;
    };
  }, [api, rigId, effect.id, paramsKey]);

  const commit = (parameterId: string, value: InternalParamValue) => {
    void rigStore.setNativeEffectParams(rigId, effect.id, { [parameterId]: value });
  };

  return (
    <div className={deviceStyles.parameters} aria-label={`${effect.name} parameters`}>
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
                onChange={(event) => commit(id, event.currentTarget.checked)}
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
                onChange={(event) => commit(id, event.currentTarget.value)}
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

        const min = parameter.min ?? 0;
        const max = parameter.max ?? 1;
        const current = typeof parameter.nativeValue === 'number' ? parameter.nativeValue : min;
        const percent = max > min ? ((current - min) / (max - min)) * 100 : 0;
        return (
          <div key={id} className={deviceStyles.parameter}>
            <label htmlFor={inputId} title={name}>
              {name}
            </label>
            <input
              className={controls.fillSlider}
              style={{ '--fill-start': '0%', '--fill-end': `${percent}%` } as CSSProperties}
              id={inputId}
              type="range"
              min={min}
              max={max}
              step="any"
              value={current}
              onChange={(event) => commit(id, Number(event.currentTarget.value))}
            />
            <span className={deviceStyles.parameterValue}>
              <output title={name}>{parameter.displayValue}</output>
            </span>
          </div>
        );
      })}
    </div>
  );
}
