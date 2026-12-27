import { afterEach, describe, expect, it, vi } from 'vitest';
import type { TransportStatus } from '@/model/generated';
import { HeardTransport } from '@/native/output/heard-transport';

function status(overrides: Partial<TransportStatus> = {}): TransportStatus {
  return {
    state: 'playing',
    revision: 1,
    timelineTick: 0,
    timelineSample: 0,
    audioClockSample: 0,
    sampleRate: 48_000,
    appliedCommandSequence: 0,
    recordingPhase: 'idle',
    recordingStartTick: 0,
    recordingPassOrdinal: 0,
    armedTrackIds: [],
    instrumentFaults: [],
    clockGeneration: 1,
    discontinuity: 0,
    ...overrides,
  };
}

describe('HeardTransport', () => {
  afterEach(() => {
    vi.useRealTimers();
  });

  it('delivers a status only after the audio at its clock has been heard', () => {
    // Arrange
    vi.useFakeTimers();
    const delivered: TransportStatus[] = [];
    const heard = new HeardTransport((value) => delivered.push(value));
    heard.setListening(true);
    heard.setBuffered(true);
    const earlier = status({ audioClockSample: 1000, clockGeneration: 0x1_0000_0005 });

    // Act and assert: audio short of the status clock does not release it.
    heard.accept(earlier);
    expect(delivered).toEqual([]);
    heard.heard(5, 500, 0);
    expect(delivered).toEqual([]);

    // Act and assert: the release waits for the output latency and keeps only the newest status.
    const first = status({ audioClockSample: 1400, clockGeneration: 0x1_0000_0005 });
    heard.accept(first);
    heard.heard(5, 1500, 0.05);
    vi.advanceTimersByTime(49);
    expect(delivered).toEqual([]);
    vi.advanceTimersByTime(1);
    expect(delivered).toEqual([first]);

    // Act and assert: unmatched statuses are still released after one second.
    const second = status({ audioClockSample: 2000, clockGeneration: 0x1_0000_0005 });
    heard.accept(second);
    vi.advanceTimersByTime(999);
    expect(delivered).toEqual([first]);
    vi.advanceTimersByTime(1);
    expect(delivered).toEqual([first, second]);

    // Act and assert: playing without buffered audio still waits, while stopped does not.
    const waitingPlaying = status({ audioClockSample: 3000, clockGeneration: 0x1_0000_0005 });
    heard.accept(waitingPlaying);
    heard.setBuffered(false);
    expect(delivered).toEqual([first, second]);
    vi.advanceTimersByTime(1000);
    expect(delivered).toEqual([first, second, waitingPlaying]);

    heard.setBuffered(true);
    const olderStopped = status({
      state: 'stopped',
      audioClockSample: 4000,
      clockGeneration: 0x1_0000_0005,
    });
    const newerStopped = status({
      state: 'stopped',
      audioClockSample: 4100,
      clockGeneration: 0x1_0000_0005,
    });
    heard.accept(olderStopped);
    heard.accept(newerStopped);
    heard.setBuffered(false);
    expect(delivered).toEqual([first, second, waitingPlaying, newerStopped]);
  });

  it('discards statuses from before a seek until a newer one arrives or filtering ends', () => {
    // Arrange
    vi.useFakeTimers();
    const delivered: TransportStatus[] = [];
    const heard = new HeardTransport((value) => delivered.push(value));
    heard.setListening(true);
    heard.setBuffered(true);
    const beforeSeek = status({ audioClockSample: 100, appliedCommandSequence: 10 });
    heard.accept(beforeSeek);

    // Act and assert: pending and delayed pre-seek statuses are dropped.
    heard.noteSeekCommand();
    const stale = status({ audioClockSample: 150, appliedCommandSequence: 9 });
    heard.accept(stale);
    expect(delivered).toEqual([]);

    // Act and assert: a newer command sequence ends the filter.
    const afterSeek = status({ audioClockSample: 200, appliedCommandSequence: 11 });
    heard.accept(afterSeek);
    heard.heard(1, 300, 0);
    expect(delivered).toEqual([afterSeek]);

    // Act and assert: the filter also ends after one second.
    heard.noteSeekCommand();
    const repeated = status({ audioClockSample: 250, appliedCommandSequence: 11 });
    heard.accept(repeated);
    vi.advanceTimersByTime(1000);
    heard.accept(repeated);
    heard.heard(1, 400, 0);
    expect(delivered).toEqual([afterSeek, repeated]);

    // Act and assert: a changed clock generation ends the filter immediately.
    heard.noteSeekCommand();
    const restarted = status({
      audioClockSample: 50,
      appliedCommandSequence: 1,
      clockGeneration: 0x1_0000_0002,
    });
    heard.accept(restarted);
    heard.heard(2, 100, 0);
    expect(delivered).toEqual([afterSeek, repeated, restarted]);
  });
});
