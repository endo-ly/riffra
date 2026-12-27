import clsx from 'clsx';
import { useRef, type ComponentProps, type KeyboardEvent, type PointerEvent } from 'react';
import styles from './Slider.module.css';

interface SliderProps extends Pick<
  ComponentProps<'div'>,
  'ref' | 'style' | 'className' | 'aria-label' | 'aria-valuenow' | 'aria-valuetext'
> {
  /** Current position from 0 to 1, read when a drag starts. */
  getPosition: () => number;
  /** Distance of one arrow key press, from 0 to 1. */
  step: number;
  /**
   * `jump` moves to the point that is touched; `grab` keeps the position and
   * moves with the finger, so touching it never changes the value by itself.
   */
  touch: 'jump' | 'grab';
  disabled?: boolean;
  onBegin?: () => void;
  onSlide: (position: number) => void;
  onEnd: (position: number) => void;
  onCancel: () => void;
}

const clamp = (position: number) => Math.min(1, Math.max(0, position));

/** A horizontal slider for fingers, drawn from the `--position` custom property. */
export function Slider({
  getPosition,
  step,
  touch,
  disabled = false,
  onBegin,
  onSlide,
  onEnd,
  onCancel,
  className,
  ...rootProps
}: SliderProps) {
  const drag = useRef<{
    pointerId: number;
    startX: number;
    start: number;
    position: number;
  } | null>(null);

  const onPointerDown = (event: PointerEvent<HTMLDivElement>) => {
    // The slider owns its drag; a sheet around it must not follow the finger.
    event.stopPropagation();
    if (disabled || drag.current || event.button !== 0) return;
    const bounds = event.currentTarget.getBoundingClientRect();
    const position =
      touch === 'jump' ? clamp((event.clientX - bounds.left) / bounds.width) : getPosition();
    event.currentTarget.setPointerCapture(event.pointerId);
    drag.current = {
      pointerId: event.pointerId,
      startX: event.clientX,
      start: position,
      position,
    };
    onBegin?.();
    if (touch === 'jump') onSlide(position);
  };
  const onPointerMove = (event: PointerEvent<HTMLDivElement>) => {
    const current = drag.current;
    if (current?.pointerId !== event.pointerId) return;
    const { width } = event.currentTarget.getBoundingClientRect();
    current.position = clamp(current.start + (event.clientX - current.startX) / width);
    onSlide(current.position);
  };
  const finish = (event: PointerEvent<HTMLDivElement>) => {
    const current = drag.current;
    if (current?.pointerId !== event.pointerId) return;
    drag.current = null;
    if (event.type === 'pointerup') onEnd(current.position);
    else onCancel();
  };
  const onKeyDown = (event: KeyboardEvent) => {
    const direction = event.key === 'ArrowRight' ? 1 : event.key === 'ArrowLeft' ? -1 : 0;
    if (disabled || direction === 0) return;
    event.preventDefault();
    const position = clamp(getPosition() + direction * step);
    onBegin?.();
    onSlide(position);
    onEnd(position);
  };

  return (
    <div
      {...rootProps}
      className={clsx(styles.slider, className)}
      role="slider"
      tabIndex={disabled ? -1 : 0}
      aria-disabled={disabled || undefined}
      onPointerDown={onPointerDown}
      onPointerMove={onPointerMove}
      onPointerUp={finish}
      onPointerCancel={finish}
      onKeyDown={onKeyDown}
    >
      <span className={styles.track}>
        <span className={styles.fill} />
      </span>
      <span className={styles.rail}>
        <span className={styles.thumb} />
      </span>
    </div>
  );
}
