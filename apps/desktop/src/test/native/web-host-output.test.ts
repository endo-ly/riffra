// @vitest-environment jsdom

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { PlaybackBlockMessage } from '@/native/output/playout-messages';
import { encodeOutputFrame } from '@/test/support/output-frame';
import { WebHostOutput } from '@/native/output/web-host-output';

class FakeAudioWorkletNode {
  static instances: FakeAudioWorkletNode[] = [];

  readonly port = {
    onmessage: null as ((event: MessageEvent<unknown>) => void) | null,
    postMessage: vi.fn(),
    close: vi.fn(),
  };
  readonly connect = vi.fn();
  readonly disconnect = vi.fn();

  constructor() {
    FakeAudioWorkletNode.instances.push(this);
  }
}

class FakeAudioContext {
  readonly destination = {};
  readonly audioWorklet = { addModule: vi.fn(async () => undefined) };
  readonly resume = vi.fn(async () => undefined);
  readonly close = vi.fn(async () => undefined);
  readonly outputLatency = 0;
}

class FakeWebSocket {
  static instances: FakeWebSocket[] = [];

  readonly url: string;
  binaryType = '';
  readyState = 0;
  closed = false;
  onopen: ((event: Event) => void) | null = null;
  onmessage: ((event: MessageEvent) => void) | null = null;
  onclose: ((event: CloseEvent) => void) | null = null;

  constructor(url: string) {
    this.url = url;
    FakeWebSocket.instances.push(this);
  }

  open(): void {
    if (this.closed) return;
    this.readyState = 1;
    this.onopen?.(new Event('open'));
  }

  receive(data: ArrayBuffer): void {
    this.onmessage?.({ data } as MessageEvent);
  }

  close(): void {
    if (this.closed) return;
    this.closed = true;
    this.readyState = 3;
    this.onclose?.({ code: 1000, reason: '' } as CloseEvent);
  }

  serverClose(code: number, reason = ''): void {
    this.closed = true;
    this.readyState = 3;
    this.onclose?.({ code, reason } as CloseEvent);
  }
}

function outputBlock(audioClockSample: number, clockGeneration: number): ArrayBuffer {
  return encodeOutputFrame({
    kind: 'block',
    sampleRate: 48_000,
    clockGeneration,
    audioClockSample,
    left: new Int16Array(4).fill(1000),
    right: new Int16Array(4).fill(-1000),
  });
}

const flush = async (turns = 10) => {
  for (let index = 0; index < turns; index += 1) await Promise.resolve();
};

const outputs: WebHostOutput[] = [];

function createOutput() {
  const output = new WebHostOutput({ blockHeard: vi.fn(), bufferedChanged: vi.fn() });
  outputs.push(output);
  return output;
}

describe('WebHostOutput', () => {
  beforeEach(() => {
    FakeWebSocket.instances = [];
    FakeAudioWorkletNode.instances = [];
    vi.stubGlobal('AudioContext', FakeAudioContext);
    vi.stubGlobal('AudioWorkletNode', FakeAudioWorkletNode);
    vi.stubGlobal('WebSocket', FakeWebSocket);
  });

  afterEach(() => {
    for (const output of outputs.splice(0)) output.dispose();
    vi.unstubAllGlobals();
    vi.useRealTimers();
  });

  it('keeps the previous connection audible until its replacement opens and ignores its own 4001', async () => {
    // Arrange
    const output = createOutput();
    const started = output.start(false);
    await flush();
    const oldSocket = FakeWebSocket.instances[0]!;
    oldSocket.open();
    await started;
    const node = FakeAudioWorkletNode.instances[0]!;

    // Act: ask for silence; the replacement socket is still opening.
    output.setDeviceSilenced(true);
    const newSocket = FakeWebSocket.instances[1]!;
    expect(newSocket.url).toContain('/api/output?silenceDevice=true');
    expect(oldSocket.closed).toBe(false);

    // Assert: blocks from the previous connection still reach the worklet.
    oldSocket.receive(outputBlock(111, 7));
    expect(node.port.postMessage).toHaveBeenCalledTimes(1);
    const first = node.port.postMessage.mock.calls[0]![0] as PlaybackBlockMessage;
    expect(first.clockGeneration).toBe(7);
    expect(first.audioClockSample).toBe(111);

    // Assert: the old connection's replacement close does not return to idle.
    oldSocket.serverClose(4001, 'Replaced');
    expect(output.state.kind).toBe('listening');

    // Act and assert: the replacement starts carrying the output.
    newSocket.open();
    newSocket.receive(outputBlock(222, 8));
    expect(node.port.postMessage).toHaveBeenCalledTimes(2);
    const second = node.port.postMessage.mock.calls[1]![0] as PlaybackBlockMessage;
    expect(second.clockGeneration).toBe(8);
    expect(second.audioClockSample).toBe(222);
    expect(output.state.kind).toBe('listening');
    output.stop();
  });

  it('restores the previous connection and retries the intended silence after a failed replacement', async () => {
    // Arrange
    vi.useFakeTimers();
    const output = createOutput();
    const started = output.start(false);
    await flush();
    const oldSocket = FakeWebSocket.instances[0]!;
    oldSocket.open();
    await started;

    // Act: the replacement for silence fails before opening.
    output.setDeviceSilenced(true);
    const firstReplacement = FakeWebSocket.instances[1]!;
    firstReplacement.serverClose(1006, 'replacement failed');
    await flush();

    // Assert: the previous connection stays audible and another replacement is scheduled.
    expect(output.state.kind).toBe('listening');
    expect(oldSocket.closed).toBe(false);
    await vi.advanceTimersByTimeAsync(1_000);
    const secondReplacement = FakeWebSocket.instances[2]!;
    expect(secondReplacement.url).toContain('/api/output?silenceDevice=true');
    secondReplacement.serverClose(1006, 'replacement failed again');
    await flush();

    // Act: the old connection is replaced by another device after the rollback.
    oldSocket.serverClose(4001, 'Replaced');
    await vi.advanceTimersByTimeAsync(60_000);

    // Assert
    expect(output.state.kind).toBe('idle');
    expect(FakeWebSocket.instances).toHaveLength(3);
    output.stop();
  });

  it('reconnects when the old connection closes while a failed replacement waits to retry', async () => {
    // Arrange
    vi.useFakeTimers();
    const output = createOutput();
    const started = output.start(false);
    await flush();
    const oldSocket = FakeWebSocket.instances[0]!;
    oldSocket.open();
    await started;

    // Act: a silence replacement fails and schedules a retry, then the old connection closes.
    output.setDeviceSilenced(true);
    FakeWebSocket.instances[1]!.serverClose(1006, 'replacement failed');
    await flush();
    oldSocket.serverClose(1006, 'old connection lost');
    await flush();

    // Assert: the connection loss is retried rather than swallowing the retry timer.
    expect(output.state.kind).toBe('connecting');
    await vi.advanceTimersByTimeAsync(1_000);
    expect(FakeWebSocket.instances).toHaveLength(3);
    const retrySocket = FakeWebSocket.instances[2]!;
    expect(retrySocket.url).toContain('/api/output?silenceDevice=true');
    retrySocket.open();
    await flush();
    expect(output.state.kind).toBe('listening');
    output.stop();
  });

  it('ignores keepalive frames and stops on an explicit replacement frame', async () => {
    // Arrange
    const output = createOutput();
    const started = output.start(false);
    await flush();
    const socket = FakeWebSocket.instances[0]!;
    socket.open();
    await started;
    const node = FakeAudioWorkletNode.instances[0]!;

    // Act: a keepalive carries no audio and changes nothing.
    socket.receive(encodeOutputFrame({ kind: 'keepalive' }));

    // Assert
    expect(node.port.postMessage).not.toHaveBeenCalled();
    expect(output.state.kind).toBe('listening');

    // Act: an explicit replacement notice ends this listener like the 4001 close.
    socket.receive(encodeOutputFrame({ kind: 'replaced' }));

    // Assert
    expect(output.state.kind).toBe('idle');
    expect(socket.closed).toBe(true);
    output.stop();
  });

  it('returns to idle without reconnecting when another device replaces this listener', async () => {
    // Arrange
    vi.useFakeTimers();
    const output = createOutput();
    const started = output.start(false);
    await flush();
    const socket = FakeWebSocket.instances[0]!;
    socket.open();
    await started;

    // Act
    socket.serverClose(4001, 'Replaced');

    // Assert
    expect(output.state.kind).toBe('idle');
    expect(FakeWebSocket.instances).toHaveLength(1);
    await vi.advanceTimersByTimeAsync(60_000);
    expect(FakeWebSocket.instances).toHaveLength(1);
    output.stop();
  });
});
