import { secondsToTicks, ticksToSeconds } from '@/model/timebase';
import { useEffect, useMemo, useRef, useState, type MutableRefObject } from 'react';
import type {
  AutomationInterpolation,
  AutomationLane,
  AutomationPoint,
  AutomationTarget,
  ProjectTimebase,
} from '@/model/generated';
import { automationTargetKey, automationValueAt, type AutomationOption } from '@/model/automation';
import { isEditableTypingTarget } from '@/shared/input';
import { usePointerGesture } from '@/shared/hooks/usePointerGesture';
import { useAutomationValueDisplay } from '@/shared/hooks/useAutomationValueDisplay';
import styles from './AutomationLane.module.css';

const HEIGHT = 128;

function laneY(value: number, min: number, max: number) {
  return max === min ? 0 : ((max - value) / (max - min)) * HEIGHT;
}

interface CurveOptions {
  points: readonly AutomationPoint[];
  interpolation: AutomationInterpolation;
  pixelsPerTick: number;
  timelineWidth: number;
  timebase: ProjectTimebase;
  baseValue: number | undefined;
  min: number;
  max: number;
}

/** Vertices of the automation curve in the `points` format of an SVG polyline. */
function curveVertices(options: CurveOptions): string {
  const { points, interpolation, pixelsPerTick, timebase, min, max } = options;
  const [firstPoint] = points;
  const lastPoint = points.at(-1);
  if (!firstPoint || !lastPoint) return '';
  const vertex = (tick: number, value: number) =>
    `${tick * pixelsPerTick},${laneY(value, min, max)}`;
  return [
    `0,${laneY(firstPoint.value, min, max)}`,
    ...points.flatMap((point, index) => {
      const current = vertex(point.tick, point.value);
      const nextPoint = points[index + 1];
      const previousPoint = points[index - 1];
      if (typeof interpolation === 'object' && index > 0) {
        const start = ticksToSeconds(point.tick, timebase);
        const end = Math.min(
          start + interpolation.linearAmplitude.durationSeconds,
          nextPoint ? ticksToSeconds(nextPoint.tick, timebase) : Infinity,
        );
        return Array.from({ length: 9 }, (_, step) => {
          const tick = secondsToTicks(start + ((end - start) * step) / 8, timebase);
          return vertex(
            tick,
            automationValueAt(points, interpolation, tick, options.baseValue ?? 0, timebase),
          );
        });
      }
      return interpolation === 'step' && previousPoint
        ? [vertex(point.tick, previousPoint.value), current]
        : [current];
    }),
    `${options.timelineWidth},${laneY(lastPoint.value, min, max)}`,
  ].join(' ');
}

interface AutomationLaneViewProps {
  timebase: ProjectTimebase;
  option: AutomationOption;
  options: AutomationOption[];
  lane?: AutomationLane;
  error?: string | null;
  timelineWidth: number;
  pixelsPerTick: number;
  playheadTick: number;
  playheadTickRef: MutableRefObject<number>;
  previewScope: string;
  snapTick: (tick: number, temporaryOff?: boolean) => number;
  onTarget: (target: AutomationTarget) => void;
  onClose: () => void;
  onPreview: (value: number | null, token: number) => void | Promise<void>;
  formatValue?: (value: number) => Promise<string>;
  onCommit: (
    points: AutomationPoint[],
    interpolation: AutomationInterpolation,
  ) => void | Promise<unknown>;
}

export function AutomationLaneView(props: AutomationLaneViewProps) {
  const { min, max, unit: label, name, staticValue: baseValue } = props.option;
  const { formatValue, previewScope } = props;
  const startGesture = usePointerGesture();
  const interpolation = props.lane?.interpolation ?? (props.option.discrete ? 'step' : 'linear');
  const pendingPreview = useRef<{
    value: number | null;
    token: number;
    onPreview: AutomationLaneViewProps['onPreview'];
  } | null>(null);
  const previewDraining = useRef(false);
  const drainPreview = useRef<() => void>(() => undefined);
  drainPreview.current = () => {
    if (previewDraining.current) return;
    previewDraining.current = true;
    void (async () => {
      while (pendingPreview.current) {
        const request = pendingPreview.current;
        pendingPreview.current = null;
        try {
          await request.onPreview(request.value, request.token);
        } catch {
          // A failed preview must not block a newer value or the final clear.
        }
      }
      previewDraining.current = false;
      if (pendingPreview.current) drainPreview.current();
    })();
  };
  const queuePreview = (value: number | null, token: number) => {
    pendingPreview.current = { value, token, onPreview: props.onPreview };
    drainPreview.current();
  };
  useEffect(() => startGesture.cancel(), [previewScope, startGesture]);
  const [points, setPoints] = useState(props.lane?.points ?? []);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  useEffect(() => {
    startGesture.cancel();
    setPoints(props.lane?.points ?? []);
  }, [props.lane, startGesture]);

  const effectiveValue =
    baseValue === undefined
      ? undefined
      : automationValueAt(points, interpolation, props.playheadTick, baseValue, props.timebase);
  const effectiveText = useAutomationValueDisplay(effectiveValue, formatValue);

  const yForValue = (value: number) => laneY(value, min, max);
  const valueFromY = (clientY: number, top: number) => {
    if (max === min) return min;
    const amount = Math.min(1, Math.max(0, 1 - (clientY - top) / HEIGHT));
    const optionSteps = props.option.steps;
    if (props.option.discrete && optionSteps !== undefined && optionSteps >= 2) {
      const steps = optionSteps - 1;
      const snapped = Math.round(amount * steps) / steps;
      return min + snapped * (max - min);
    }
    const value = min + amount * (max - min);
    return label === 'dB' ? Math.round(value * 10) / 10 : Math.round(value * 100) / 100;
  };

  const addPoint = (event: React.PointerEvent<HTMLDivElement>) => {
    if (event.button !== 0 || event.target !== event.currentTarget) return;
    const bounds = event.currentTarget.getBoundingClientRect();
    const tick = props.snapTick((event.clientX - bounds.left) / props.pixelsPerTick, event.altKey);
    const point: AutomationPoint = {
      id:
        points.find((point) => point.tick === tick)?.id ??
        `automation-point:${crypto.randomUUID()}`,
      tick,
      value: valueFromY(event.clientY, bounds.top),
    };
    const next = [...points.filter((candidate) => candidate.tick !== point.tick), point].sort(
      (left, right) => left.tick - right.tick,
    );
    setPoints(next);
    setSelectedId(point.id);
    void props.onCommit(next, interpolation);
  };

  const movePoint = (event: React.PointerEvent<HTMLButtonElement>, pointId: string) => {
    event.preventDefault();
    event.stopPropagation();
    setSelectedId(pointId);
    event.currentTarget.parentElement?.focus();
    const lane = event.currentTarget.parentElement;
    if (!lane) return;
    const bounds = lane.getBoundingClientRect();
    let preview = points;
    const previewToken = crypto.getRandomValues(new Uint32Array(1))[0] || 1;
    const move = (pointer: PointerEvent) => {
      const ordered = [...preview].sort((left, right) => left.tick - right.tick);
      const index = ordered.findIndex((point) => point.id === pointId);
      if (index < 0) return;
      const previous = ordered[index - 1];
      const previousTick = previous ? previous.tick + 1 : 0;
      const next = ordered[index + 1];
      const nextTick = next ? next.tick - 1 : Number.MAX_SAFE_INTEGER;
      const tick = Math.min(
        nextTick,
        Math.max(
          previousTick,
          props.snapTick((pointer.clientX - bounds.left) / props.pixelsPerTick, pointer.altKey),
        ),
      );
      preview = ordered.map((point) =>
        point.id === pointId
          ? { ...point, tick, value: valueFromY(pointer.clientY, bounds.top) }
          : point,
      );
      setPoints(preview);
      queuePreview(
        automationValueAt(
          preview,
          interpolation,
          props.playheadTickRef.current,
          baseValue ?? 0,
          props.timebase,
        ),
        previewToken,
      );
    };
    const finish = () => {
      void Promise.resolve(props.onCommit(preview, interpolation)).finally(() =>
        queuePreview(null, previewToken),
      );
    };
    const cancel = () => {
      setPoints(props.lane?.points ?? []);
      queuePreview(null, previewToken);
    };
    startGesture(
      event,
      { onMove: move, onEnd: finish, onCancel: cancel },
      { cancelOnEscape: true },
    );
  };

  const { pixelsPerTick, timelineWidth, timebase } = props;
  const vertices = useMemo(
    () =>
      curveVertices({
        points,
        interpolation,
        pixelsPerTick,
        timelineWidth,
        timebase,
        baseValue,
        min,
        max,
      }),
    [points, interpolation, pixelsPerTick, timelineWidth, timebase, baseValue, min, max],
  );
  return (
    <div className={styles.automationRow}>
      <aside className={styles.automationHeader}>
        <strong>AUTOMATION · READ</strong>
        <button type="button" onClick={props.onClose} aria-label={`Close ${name} automation`}>
          ×
        </button>
        <select
          aria-label="Automation target"
          value={automationTargetKey(props.option.target)}
          onChange={(event) => {
            const selected = props.options.find(
              (option) => automationTargetKey(option.target) === event.target.value,
            );
            if (selected) props.onTarget(selected.target);
          }}
        >
          {props.options.map((option) => (
            <option
              key={automationTargetKey(option.target)}
              value={automationTargetKey(option.target)}
            >
              {option.name}
            </option>
          ))}
        </select>
        <select
          aria-label="Automation interpolation"
          value={typeof interpolation === 'string' ? interpolation : 'linearAmplitude'}
          disabled={!points.length}
          onChange={(event) =>
            void props.onCommit(points, event.target.value as AutomationInterpolation)
          }
        >
          <option value="linear" disabled={props.option.discrete}>
            Linear
          </option>
          <option value="linearAmplitude" disabled>
            Amplitude transition
          </option>
          <option value="step">Step</option>
        </select>
        <span title={props.error ?? undefined}>
          {props.error ?? `Static: ${baseValue === undefined ? '—' : baseValue} ${label}`}
          {effectiveValue !== undefined && (
            <small> Current: {effectiveText ?? `${effectiveValue.toFixed(3)} ${label}`}</small>
          )}
        </span>
      </aside>
      <div
        className={styles.automationLane}
        style={{ width: props.timelineWidth }}
        tabIndex={0}
        aria-label={`${name} automation`}
        onPointerDown={addPoint}
        onKeyDown={(event) => {
          if (event.key !== 'Delete' || !selectedId) return;
          if (isEditableTypingTarget(event.target)) return;
          event.preventDefault();
          const next = points.filter((point) => point.id !== selectedId);
          setPoints(next);
          setSelectedId(null);
          void props.onCommit(next, interpolation);
        }}
      >
        {baseValue !== undefined && (
          <span
            className={styles.automationBase}
            style={{ top: yForValue(Math.min(max, Math.max(min, baseValue))) }}
          />
        )}
        <svg width={props.timelineWidth} height={HEIGHT} aria-hidden="true">
          <polyline points={vertices} />
        </svg>
        {points.map((point) => (
          <button
            key={point.id}
            className={
              selectedId === point.id ? styles.automationPointSelected : styles.automationPoint
            }
            style={{
              left: point.tick * props.pixelsPerTick,
              top: yForValue(point.value),
            }}
            aria-label={`${name} ${point.value}${label} at tick ${point.tick}`}
            title={`${point.value}${label} · Tick ${point.tick}`}
            onPointerDown={(event) => movePoint(event, point.id)}
          />
        ))}
      </div>
    </div>
  );
}
