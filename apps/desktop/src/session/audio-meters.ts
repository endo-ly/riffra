import { createContext, useCallback, useContext, useSyncExternalStore } from 'react';
import type { AudioMeterFrame, TrackId } from '@/model/generated';

export interface AudioMeters extends AudioMeterFrame {
  available: boolean;
}

interface ChannelAudioMeter {
  peakLeft: number;
  peakRight: number;
  rmsLeft?: number;
  rmsRight?: number;
}

const initialMeters: AudioMeters = {
  available: false,
  projectId: '',
  inputPeak: 0,
  outputPeak: 0,
  outputPeakLeft: 0,
  outputPeakRight: 0,
  preLimiterPeak: 0,
  limiterGainReductionDb: 0,
  hardClipSamples: 0,
  invalidSamples: 0,
  feedbackSuspected: false,
  trackMeters: [],
  busMeters: [],
};

function sameChannelLevels(left: ChannelAudioMeter, right: ChannelAudioMeter): boolean {
  return (
    left.peakLeft === right.peakLeft &&
    left.peakRight === right.peakRight &&
    left.rmsLeft === right.rmsLeft &&
    left.rmsRight === right.rmsRight
  );
}

function retainChannel(previous: ChannelAudioMeter | undefined | null, next: ChannelAudioMeter) {
  return previous && sameChannelLevels(previous, next) ? previous : next;
}

function sameMeters(left: AudioMeters, right: AudioMeters): boolean {
  if (
    left.projectId === right.projectId &&
    left.inputPeak === right.inputPeak &&
    left.available === right.available &&
    left.outputPeak === right.outputPeak &&
    left.outputPeakLeft === right.outputPeakLeft &&
    left.outputPeakRight === right.outputPeakRight &&
    left.preLimiterPeak === right.preLimiterPeak &&
    left.limiterGainReductionDb === right.limiterGainReductionDb &&
    left.hardClipSamples === right.hardClipSamples &&
    left.invalidSamples === right.invalidSamples &&
    left.feedbackSuspected === right.feedbackSuspected
  ) {
    if (
      left.busMeters.length !== right.busMeters.length ||
      !left.busMeters.every((meter, index) => {
        const other = right.busMeters[index];
        return meter.busId === other?.busId && sameChannelLevels(meter, other);
      })
    )
      return false;
    if (left.trackMeters === right.trackMeters) return true;
    if (left.trackMeters.length !== right.trackMeters.length) return false;
    return left.trackMeters.every((meter, index) => {
      const other = right.trackMeters[index];
      return meter.trackId === other?.trackId && sameChannelLevels(meter, other);
    });
  }
  return false;
}

/**
 * The latest meter frame of one Host session. Meters change far too often to
 * travel through React state, so components subscribe here.
 */
export class AudioMetersStore {
  private current = initialMeters;
  private tracks = new Map<string, ChannelAudioMeter>();
  private buses = new Map<string, ChannelAudioMeter>();
  private master: ChannelAudioMeter | null = null;
  private readonly listeners = new Set<() => void>();
  private readonly safetyListeners = new Set<() => void>();
  private notification: ReturnType<typeof setTimeout> | null = null;

  /** Publishes a native meter frame of the active Project and marks the source as available. */
  publish(frame: AudioMeterFrame, projectId: string | null): void {
    if (projectId === null || frame.projectId !== projectId) return;
    this.apply({ ...frame, available: true });
  }

  /** Updates only the low-frequency summary carried by semantic AudioStatus events. */
  publishSummary(
    summary: Pick<AudioMeters, 'inputPeak' | 'outputPeak' | 'invalidSamples' | 'feedbackSuspected'>,
  ): void {
    this.apply({ ...this.current, ...summary });
  }

  /** Clears host-owned meter state when the active Host connection changes. */
  reset(): void {
    this.apply(initialMeters);
  }

  /** Hides the last frame while the audio runtime cannot produce new meter data. */
  markUnavailable(): void {
    this.apply(initialMeters);
  }

  /** Cancels a pending notification when the owning session unmounts. */
  dispose(): void {
    if (this.notification !== null) clearTimeout(this.notification);
    this.notification = null;
  }

  readonly subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  };

  /** Notifies only feedback transitions, which ordinary frames do not produce. */
  readonly subscribeSafety = (listener: () => void): (() => void) => {
    this.safetyListeners.add(listener);
    return () => this.safetyListeners.delete(listener);
  };

  readonly meters = (): AudioMeters => this.current;

  readonly feedbackSuspected = (): boolean => this.current.feedbackSuspected;

  trackMeter(trackId: TrackId): ChannelAudioMeter | null {
    return this.current.available ? (this.tracks.get(trackId) ?? null) : null;
  }

  busMeter(busId: string): ChannelAudioMeter | null {
    return this.current.available ? (this.buses.get(busId) ?? null) : null;
  }

  masterMeter(): ChannelAudioMeter | null {
    return this.current.available ? this.master : null;
  }

  private apply(next: AudioMeters): void {
    if (sameMeters(this.current, next)) return;
    const feedbackChanged = this.current.feedbackSuspected !== next.feedbackSuspected;
    this.tracks = new Map(
      next.trackMeters.map((meter) => [
        meter.trackId,
        retainChannel(this.tracks.get(meter.trackId), meter),
      ]),
    );
    this.buses = new Map(
      next.busMeters.map((meter) => [
        meter.busId,
        retainChannel(this.buses.get(meter.busId), meter),
      ]),
    );
    this.master = next.available
      ? retainChannel(this.master, {
          peakLeft: next.outputPeakLeft,
          peakRight: next.outputPeakRight,
        })
      : null;
    this.current = next;
    if (feedbackChanged) for (const listener of this.safetyListeners) listener();
    this.notification ??= setTimeout(() => {
      this.notification = null;
      for (const listener of this.listeners) listener();
    }, 50);
  }
}

export const AudioMetersContext = createContext<AudioMetersStore | null>(null);

function useAudioMetersStore(): AudioMetersStore {
  const store = useContext(AudioMetersContext);
  if (!store) throw new Error('SessionProvider is required');
  return store;
}

/** React hook for the small set of components that actually draw live meters. */
export function useAudioMeters(): AudioMeters {
  const { subscribe, meters } = useAudioMetersStore();
  return useSyncExternalStore(subscribe, meters, meters);
}

/** Subscribes to one channel; changes to other channels retain its snapshot. */
export function useTrackMeter(trackId: TrackId): ChannelAudioMeter | null {
  const store = useAudioMetersStore();
  const snapshot = useCallback(() => store.trackMeter(trackId), [store, trackId]);
  return useSyncExternalStore(store.subscribe, snapshot, snapshot);
}

export function useBusMeter(busId: string): ChannelAudioMeter | null {
  const store = useAudioMetersStore();
  const snapshot = useCallback(() => store.busMeter(busId), [store, busId]);
  return useSyncExternalStore(store.subscribe, snapshot, snapshot);
}

export function useMasterMeter(): ChannelAudioMeter | null {
  const store = useAudioMetersStore();
  const snapshot = useCallback(() => store.masterMeter(), [store]);
  return useSyncExternalStore(store.subscribe, snapshot, snapshot);
}

/** Subscribes only to feedback transitions; ordinary meter frames do not rerender App. */
export function useAudioFeedbackSuspected(): boolean {
  const { subscribeSafety, feedbackSuspected } = useAudioMetersStore();
  return useSyncExternalStore(subscribeSafety, feedbackSuspected, feedbackSuspected);
}
