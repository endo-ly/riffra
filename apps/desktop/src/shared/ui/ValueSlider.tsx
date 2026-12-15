import { useMemo, useRef, type CSSProperties, type KeyboardEvent, type PointerEvent } from 'react';
import type { MixRange } from '@/model/mix';
import { ADJUSTMENT_KEYS } from '@/shared/input';
import controls from './controls.module.css';

/** The edit lifecycle a slider drives: a value, its preview and one commit. */
export interface ValueControl {
  value: number;
  begin(): void;
  change(value: number): void;
  commit(value: number): Promise<void>;
  cancel(): void;
}

interface ValueSliderProps {
  control: ValueControl;
  range: MixRange;
  ariaLabel: string;
  id?: string;
  disabled?: boolean;
  /** Value the fill grows from; omitted for sliders drawn without a fill. */
  fillOrigin?: number;
  orientation?: 'horizontal' | 'vertical';
  className?: string;
}

export function ValueSlider({
  control,
  range,
  ariaLabel,
  id,
  disabled,
  fillOrigin,
  orientation = 'horizontal',
  className,
}: ValueSliderProps) {
  const style = useMemo<CSSProperties | undefined>(() => {
    if (fillOrigin === undefined) return undefined;
    const percent = (value: number) => ((value - range.min) / (range.max - range.min)) * 100;
    return {
      '--fill-start': `${Math.min(percent(control.value), percent(fillOrigin))}%`,
      '--fill-end': `${Math.max(percent(control.value), percent(fillOrigin))}%`,
      '--fill-direction': orientation === 'vertical' ? 'to top' : 'to right',
    } as CSSProperties;
  }, [control.value, fillOrigin, orientation, range.max, range.min]);

  const keyAdjusting = useRef(false);
  const onKeyDown = (event: KeyboardEvent<HTMLInputElement>) => {
    if (event.key === 'Escape') {
      event.preventDefault();
      event.stopPropagation();
      keyAdjusting.current = false;
      control.cancel();
    } else if (ADJUSTMENT_KEYS.has(event.key) && !keyAdjusting.current) {
      keyAdjusting.current = true;
      control.begin();
    }
  };

  const onKeyUp = (event: KeyboardEvent<HTMLInputElement>) => {
    if (ADJUSTMENT_KEYS.has(event.key)) {
      keyAdjusting.current = false;
      void control.commit(Number(event.currentTarget.value));
    }
  };

  const onPointerUp = (event: PointerEvent<HTMLInputElement>) => {
    void control.commit(Number(event.currentTarget.value));
  };

  return (
    <input
      id={id}
      type="range"
      className={className ?? (fillOrigin === undefined ? undefined : controls.fillSlider)}
      style={style}
      min={range.min}
      max={range.max}
      step={range.step}
      value={control.value}
      disabled={disabled}
      aria-label={ariaLabel}
      onPointerDown={control.begin}
      onChange={(event) => control.change(Number(event.currentTarget.value))}
      onPointerUp={onPointerUp}
      onPointerCancel={control.cancel}
      onKeyDown={onKeyDown}
      onKeyUp={onKeyUp}
      onBlur={(event) => {
        keyAdjusting.current = false;
        void control.commit(Number(event.currentTarget.value));
      }}
      onDoubleClick={() => {
        control.begin();
        control.change(range.defaultValue);
        void control.commit(range.defaultValue);
      }}
    />
  );
}
