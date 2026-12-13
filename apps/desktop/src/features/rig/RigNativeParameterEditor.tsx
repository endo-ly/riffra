import { useEffect, useState, type CSSProperties } from 'react';
import type {
  DeviceParameterInfo,
  EffectDevice,
  InternalEffectType,
  InternalParamValue,
} from '@/model/generated';
import { errorText } from '@/shared/errors';
import { useSession, useSessionContext } from '@/session/session-context';
import controls from '@/shared/ui/controls.module.css';
import { InlineMessage } from '@/shared/ui/message/InlineMessage';
import { NativeEffectModeSelect } from '@/features/devices/NativeEffectModeSelect';
import deviceStyles from '@/features/devices/Devices.module.css';

interface RigNativeParameterEditorProps {
  rigId: string;
  effect: EffectDevice;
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

/** Catalog-driven parameter controls for one native effect inside a Rig. */
export function RigNativeParameterEditor({ rigId, effect }: RigNativeParameterEditorProps) {
  const { api } = useSessionContext();
  const rigStore = useSession((state) => state.rig);
  const [parameters, setParameters] = useState<DeviceParameterInfo[]>([]);
  const [drafts, setDrafts] = useState<Record<string, number>>({});
  const [error, setError] = useState<string | null>(null);
  const effectType = effect.source.type === 'internal' ? effect.source.effectType : undefined;
  const paramsKey =
    effect.source.type === 'internal'
      ? JSON.stringify([effect.source.effectType, effect.source.params])
      : '';

  useEffect(() => {
    let disposed = false;
    setDrafts({});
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

  const clearDraft = (parameterId: string) => {
    setDrafts((current) => {
      const next = { ...current };
      delete next[parameterId];
      return next;
    });
  };

  const commitDraft = (parameterId: string, committed: number) => {
    const draft = drafts[parameterId];
    if (draft === undefined) return;
    clearDraft(parameterId);
    if (draft !== committed) void commitParams({ [parameterId]: draft });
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

          const min = parameter.min ?? 0;
          const max = parameter.max ?? 1;
          const committed = typeof parameter.nativeValue === 'number' ? parameter.nativeValue : min;
          const current = drafts[id] ?? committed;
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
                onChange={(event) => {
                  const value = Number(event.currentTarget.value);
                  setDrafts((draft) => ({ ...draft, [id]: value }));
                }}
                onPointerUp={() => commitDraft(id, committed)}
                onPointerCancel={() => clearDraft(id)}
                onKeyDown={(event) => {
                  if (event.key === 'Escape') clearDraft(id);
                }}
                onKeyUp={(event) => {
                  if (ADJUSTMENT_KEYS.has(event.key)) commitDraft(id, committed);
                }}
                onBlur={() => commitDraft(id, committed)}
              />
              <span className={deviceStyles.parameterValue}>
                <output title={name}>{parameter.displayValue}</output>
              </span>
            </div>
          );
        })}
      </div>
    </div>
  );
}
