import { useId } from 'react';
import type { InternalEffectType } from '@/model/generated';
import {
  nativeEffectMode,
  nativeEffectModes,
  nativeEffectWithMode,
  type NativeEffectMode,
} from '@/model/native-effects';
import controls from '@/shared/ui/controls.module.css';
import styles from './DeviceParameters.module.css';

interface NativeEffectModeSelectProps {
  effectType: InternalEffectType;
  disabled?: boolean;
  onChange: (effectType: InternalEffectType) => void;
}

function modeLabel(mode: NativeEffectMode): string {
  return mode.charAt(0).toUpperCase() + mode.slice(1);
}

/** Mode picker for a mode-carrying native effect; renders nothing otherwise. */
export function NativeEffectModeSelect({
  effectType,
  disabled = false,
  onChange,
}: NativeEffectModeSelectProps) {
  const modes = nativeEffectModes(effectType);
  const current = nativeEffectMode(effectType);
  const inputId = useId();
  if (!modes || !current) return null;
  return (
    <>
      <label htmlFor={inputId}>Mode</label>
      <select
        className={`${controls.control} ${styles.modeSelect}`}
        id={inputId}
        aria-label="Mode"
        value={current}
        disabled={disabled}
        onChange={(event) =>
          onChange(nativeEffectWithMode(effectType, event.currentTarget.value as NativeEffectMode))
        }
      >
        {modes.map((mode) => (
          <option key={mode} value={mode}>
            {modeLabel(mode)}
          </option>
        ))}
      </select>
    </>
  );
}
