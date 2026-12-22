// @vitest-environment jsdom

import { act, renderHook, waitFor } from '@testing-library/react';
import { createElement, type ReactNode } from 'react';
import { describe, expect, it, vi } from 'vitest';
import type { AudioMeterFrame } from '@/model/generated';
import { asTrackId } from '@/model/ids';
import {
  AudioMetersContext,
  AudioMetersStore,
  useAudioMeters,
  useBusMeter,
  useMasterMeter,
  useTrackMeter,
} from '@/session/audio-meters';

const trackId = asTrackId('track:meter-test');

const frame: AudioMeterFrame = {
  projectId: 'project:meter-test',
  inputPeak: 0.1,
  outputPeak: 0.2,
  outputPeakLeft: 0.15,
  outputPeakRight: 0.2,
  preLimiterPeak: 0.25,
  limiterGainReductionDb: 1.5,
  hardClipSamples: 4,
  invalidSamples: 0,
  feedbackSuspected: false,
  busMeters: [],
  trackMeters: [{ trackId, peakLeft: 0.1, peakRight: 0.2, rmsLeft: 0.05, rmsRight: 0.1 }],
};

function setup() {
  const meters = new AudioMetersStore();
  const wrapper = ({ children }: { children: ReactNode }) =>
    createElement(AudioMetersContext.Provider, { value: meters }, children);
  return { meters, wrapper };
}

describe('audio meter availability', () => {
  it('updates only the affected channel and clears removed or unavailable channels', async () => {
    const { meters, wrapper } = setup();
    const initial = {
      ...frame,
      trackMeters: [
        ...frame.trackMeters,
        {
          trackId: asTrackId('track:other'),
          peakLeft: 0.1,
          peakRight: 0.2,
          rmsLeft: 0,
          rmsRight: 0,
        },
      ],
      busMeters: [{ busId: 'bus:1', peakLeft: 0.3, peakRight: 0.4, rmsLeft: 0.1, rmsRight: 0.2 }],
    };
    act(() => meters.publish(initial, frame.projectId));
    let trackRenders = 0;
    let busRenders = 0;
    let masterRenders = 0;
    const track = renderHook(
      () => {
        trackRenders += 1;
        return useTrackMeter(trackId);
      },
      { wrapper },
    );
    const bus = renderHook(
      () => {
        busRenders += 1;
        return useBusMeter('bus:1');
      },
      { wrapper },
    );
    const master = renderHook(
      () => {
        masterRenders += 1;
        return useMasterMeter();
      },
      { wrapper },
    );
    const before = [trackRenders, busRenders, masterRenders];
    const updated = {
      ...initial,
      trackMeters: [...initial.trackMeters].reverse().map((meter) => ({
        ...meter,
        peakLeft: meter.trackId === trackId ? 0.6 : meter.peakLeft,
      })),
      busMeters: initial.busMeters.map((meter) => ({ ...meter })),
    };

    act(() => meters.publish(updated, frame.projectId));
    await waitFor(() => expect(track.result.current?.peakLeft).toBe(0.6));

    expect(trackRenders).toBeGreaterThan(before[0] ?? 0);
    expect([busRenders, masterRenders]).toEqual(before.slice(1));
    expect(bus.result.current?.peakLeft).toBe(0.3);
    expect(master.result.current?.peakLeft).toBe(frame.outputPeakLeft);

    act(() => meters.publish({ ...updated, trackMeters: [] }, frame.projectId));
    await waitFor(() => expect(track.result.current).toBeNull());
    act(() => meters.markUnavailable());
    await waitFor(() => expect(bus.result.current).toBeNull());
    expect(master.result.current).toBeNull();
  });

  it('cancels a pending meter notification when disposed', () => {
    // Arrange
    vi.useFakeTimers();
    try {
      const meters = new AudioMetersStore();
      const listener = vi.fn();
      meters.subscribe(listener);
      meters.publish(frame, frame.projectId);

      // Act
      meters.dispose();
      vi.advanceTimersByTime(100);

      // Assert
      expect(listener).not.toHaveBeenCalled();
    } finally {
      vi.useRealTimers();
    }
  });

  it('marks a real frame available and clears it when the runtime stops', async () => {
    const { meters, wrapper } = setup();
    const { result } = renderHook(() => useAudioMeters(), { wrapper });

    act(() => meters.publish({ ...frame, projectId: 'project:other' }, frame.projectId));
    expect(result.current.available).toBe(false);

    act(() => meters.publish(frame, frame.projectId));
    await waitFor(() => expect(result.current.available).toBe(true));
    expect(result.current.hardClipSamples).toBe(4);
    expect(result.current.trackMeters).toHaveLength(1);

    act(() => meters.markUnavailable());
    await waitFor(() => expect(result.current.available).toBe(false));
    expect(result.current.hardClipSamples).toBe(0);
    expect(result.current.trackMeters).toHaveLength(0);
  });
});
