// @vitest-environment jsdom

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { TransportState, TransportStatus } from '@/model/generated';
import { deferred, type Deferred } from '@/native/connection';
import {
  HostOutputStoppedError,
  type HostOutput,
  type HostOutputState,
} from '@/native/output/host-output';
import { notify } from '@/shared/notify';
import { createFakeNativeApi } from '@/test/support/fake-native-api';
import { createTestSession } from '@/test/support/session-provider';

class FakeHostOutput implements HostOutput {
  readonly starts: boolean[] = [];
  readonly silenceChanges: boolean[] = [];
  private current: HostOutputState = { kind: 'idle' };
  private readonly listeners = new Set<() => void>();
  private waiter: Deferred<void> | null = null;

  get state(): HostOutputState {
    return this.current;
  }

  subscribe(listener: () => void): () => void {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  }

  start(silenceDevice: boolean): Promise<void> {
    this.starts.push(silenceDevice);
    if (this.current.kind === 'listening') return Promise.resolve();
    if (this.waiter) return this.waiter.promise;
    this.setState({ kind: 'connecting' });
    this.waiter = deferred<void>();
    return this.waiter.promise;
  }

  setDeviceSilenced(silenceDevice: boolean): void {
    this.silenceChanges.push(silenceDevice);
  }

  stop(): void {
    const waiter = this.waiter;
    this.waiter = null;
    this.setState({ kind: 'idle' });
    waiter?.reject(new HostOutputStoppedError());
  }

  open(): void {
    const waiter = this.waiter;
    this.waiter = null;
    this.setState({ kind: 'listening' });
    waiter?.resolve();
  }

  fail(reason = 'The computer could not send its sound to this device.'): void {
    const waiter = this.waiter;
    this.waiter = null;
    this.setState({ kind: 'failed', reason });
    waiter?.reject(new Error(reason));
  }

  private setState(next: HostOutputState): void {
    this.current = next;
    for (const listener of [...this.listeners]) listener();
  }
}

function transportStatus(state: TransportState): TransportStatus {
  return {
    state,
    revision: 0,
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
    clockGeneration: 0,
    discontinuity: 0,
  };
}

beforeEach(() => {
  localStorage.clear();
});

afterEach(() => {
  vi.restoreAllMocks();
});

describe('listening before playback', () => {
  it('waits for this device to listen before sending transport.play from stopped', async () => {
    // Arrange
    const output = new FakeHostOutput();
    const api = createFakeNativeApi({ output });
    const session = createTestSession(api);

    // Act: Play starts the connection synchronously and holds the transport command.
    const playing = session.actions.transport.play();

    // Assert
    expect(output.starts).toEqual([true]);
    expect(api.calls).not.toContain('playTimeline');

    output.open();
    await playing;

    expect(api.calls.filter((call) => call === 'playTimeline')).toHaveLength(1);
  });

  it('does not play and reports once when this device cannot listen', async () => {
    // Arrange
    const output = new FakeHostOutput();
    const api = createFakeNativeApi({ output });
    const session = createTestSession(api);
    const errors = vi.spyOn(notify, 'error');

    // Act
    const playing = session.actions.transport.play();
    output.fail('No audio route to this device.');
    await playing;

    // Assert
    expect(api.calls).not.toContain('playTimeline');
    expect(errors).toHaveBeenCalledTimes(1);
    expect(errors.mock.calls[0]?.[1]?.cause).toBeInstanceOf(Error);
  });

  it('cancels a pending Play without reporting an error when the listener stops', async () => {
    // Arrange
    const output = new FakeHostOutput();
    const api = createFakeNativeApi({ output });
    const session = createTestSession(api);
    const errors = vi.spyOn(notify, 'error');

    // Act
    const playing = session.actions.transport.play();
    output.stop();
    await playing;

    // Assert
    expect(api.calls).not.toContain('playTimeline');
    expect(errors).not.toHaveBeenCalled();
  });

  it('only connects when Play is pressed while the Host is already playing elsewhere', async () => {
    // Arrange
    const output = new FakeHostOutput();
    const api = createFakeNativeApi({ output });
    const session = createTestSession(api);
    session.store.dispatchHostEvent({
      type: 'transportStatusChanged',
      status: transportStatus('playing'),
    });

    // Act
    const toggling = session.actions.transport.togglePlayback();

    // Assert: the table chooses Play, which connects this device without a Host command.
    expect(output.starts).toEqual([true]);
    expect(api.calls).not.toContain('playTimeline');
    expect(api.calls).not.toContain('pauseTimeline');

    output.open();
    await toggling;
    expect(api.calls).not.toContain('playTimeline');
    expect(api.calls).not.toContain('pauseTimeline');
  });

  it('uses the saved Computer speakers setting for silencing and later changes', async () => {
    // Arrange
    localStorage.setItem('riffra.computerSpeakers', 'true');
    const output = new FakeHostOutput();
    const api = createFakeNativeApi({ output });
    const session = createTestSession(api);

    // Act: Computer speakers is on, so the Host may keep playing on this computer.
    const playing = session.actions.transport.play();
    expect(output.starts).toEqual([false]);
    output.open();
    await playing;

    // Act: turning Computer speakers off silences the computer and saves the choice.
    session.actions.workspace.setComputerSpeakers(false);

    // Assert
    expect(output.silenceChanges).toEqual([true]);
    expect(localStorage.getItem('riffra.computerSpeakers')).toBe('false');
  });
});
