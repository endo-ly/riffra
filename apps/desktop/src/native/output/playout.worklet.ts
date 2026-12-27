import { PlayoutBuffer } from './playout-buffer';
import type {
  PlaybackBufferedMessage,
  PlaybackClockMessage,
  PlaybackFromWorkletMessage,
  PlaybackToWorkletMessage,
} from './playout-messages';

declare const sampleRate: number;

declare class AudioWorkletProcessor {
  readonly port: MessagePort;
  constructor(options?: unknown);
  process(inputs: Float32Array[][], outputs: Float32Array[][]): boolean;
}

declare function registerProcessor(
  name: string,
  processor: new (options?: unknown) => AudioWorkletProcessor,
): void;

const PROCESSOR_NAME = 'riffra-playout';

class PlayoutProcessor extends AudioWorkletProcessor {
  private readonly playout: PlayoutBuffer;
  private readonly clockMessage: PlaybackClockMessage = {
    type: 'clock',
    clockGeneration: 0,
    audioClockSample: 0,
  };
  private readonly bufferedMessage: PlaybackBufferedMessage = {
    type: 'buffered',
    buffered: false,
  };
  private reportedBuffered = false;

  constructor() {
    super();
    this.playout = new PlayoutBuffer(sampleRate);
    this.port.onmessage = (event: MessageEvent<PlaybackToWorkletMessage>) => {
      const message = event.data;
      if (message.type === 'block') {
        this.playout.pushBlock(
          message.left,
          message.right,
          message.sampleRate,
          message.clockGeneration,
          message.audioClockSample,
        );
      }
    };
  }

  private readonly reportBlock = (clockGeneration: number, audioClockSample: number): void => {
    this.clockMessage.clockGeneration = clockGeneration;
    this.clockMessage.audioClockSample = audioClockSample;
    this.port.postMessage(this.clockMessage as PlaybackFromWorkletMessage);
  };

  process(_inputs: Float32Array[][], outputs: Float32Array[][]): boolean {
    const output = outputs[0];
    if (!output || output.length < 2) return true;
    const left = output[0]!;
    const right = output[1]!;
    this.playout.render(left, right, left.length, this.reportBlock);
    const buffered = this.playout.hasBufferedAudio();
    if (buffered !== this.reportedBuffered) {
      this.reportedBuffered = buffered;
      this.bufferedMessage.buffered = buffered;
      this.port.postMessage(this.bufferedMessage as PlaybackFromWorkletMessage);
    }
    return true;
  }
}

registerProcessor(PROCESSOR_NAME, PlayoutProcessor);
