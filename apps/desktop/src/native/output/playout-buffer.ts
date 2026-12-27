const TARGET_MS = 120;
const MAX_MS = 400;
const SPEED_RANGE = 0.005;
const SMOOTHING_SECONDS = 1;
const FRAME_CAPACITY = 262_144;
const BLOCK_CAPACITY = 1024;

export type BlockPlayed = (clockGeneration: number, audioClockSample: number) => void;

/** Stereo playout queue that adapts to the Host clock and resamples to the output device. */
export class PlayoutBuffer {
  private readonly outputSampleRate: number;
  private readonly left = new Float32Array(FRAME_CAPACITY);
  private readonly right = new Float32Array(FRAME_CAPACITY);
  private readonly blockEnds = new Float64Array(BLOCK_CAPACITY);
  private readonly blockGenerations = new Uint32Array(BLOCK_CAPACITY);
  private readonly blockClocks = new Float64Array(BLOCK_CAPACITY);
  private metadataHead = 0;
  private metadataCount = 0;
  private inputSampleRate = 0;
  private basePosition = 0;
  private endPosition = 0;
  private cursor = 0;
  private playing = false;
  private smoothedResidualMs = TARGET_MS;

  constructor(outputSampleRate: number) {
    if (!(outputSampleRate > 0)) throw new Error('output sample rate must be positive');
    this.outputSampleRate = outputSampleRate;
  }

  pushBlock(
    left: Float32Array,
    right: Float32Array,
    sampleRate: number,
    clockGeneration: number,
    audioClockSample: number,
  ): void {
    if (left.length !== right.length) {
      throw new Error('stereo block channels must have the same length');
    }
    if (!(sampleRate > 0)) throw new Error('input sample rate must be positive');
    const frames = left.length;
    if (frames === 0) return;
    if (sampleRate !== this.inputSampleRate) {
      this.reset();
      this.inputSampleRate = sampleRate;
    }

    let write = this.endPosition % FRAME_CAPACITY;
    for (let index = 0; index < frames; index += 1) {
      this.left[write] = left[index]!;
      this.right[write] = right[index]!;
      write += 1;
      if (write === FRAME_CAPACITY) write = 0;
    }
    this.endPosition += frames;
    this.pushMetadata(this.endPosition, clockGeneration, audioClockSample);
    this.enforceOverrunLimit();
  }

  render(
    leftOut: Float32Array,
    rightOut: Float32Array,
    frames: number,
    onBlockPlayed?: BlockPlayed,
  ): void {
    if (leftOut.length < frames || rightOut.length < frames) {
      throw new Error('output buffers are smaller than the rendered frame count');
    }
    const baseStep = this.inputSampleRate > 0 ? this.inputSampleRate / this.outputSampleRate : 0;
    const smoothingAlpha = 1 / (this.outputSampleRate * SMOOTHING_SECONDS);

    for (let index = 0; index < frames; index += 1) {
      if (!this.playing) {
        if (this.bufferedMs() >= TARGET_MS) {
          this.playing = true;
          this.smoothedResidualMs = this.bufferedMs();
        } else {
          leftOut[index] = 0;
          rightOut[index] = 0;
          continue;
        }
      }

      if (this.endPosition - this.cursor < 2) {
        this.cursor = this.endPosition;
        this.reportPlayedBlocks(onBlockPlayed);
        this.basePosition = this.endPosition;
        this.playing = false;
        leftOut[index] = 0;
        rightOut[index] = 0;
        continue;
      }

      const residualMs = ((this.endPosition - this.cursor) / this.inputSampleRate) * 1000;
      this.smoothedResidualMs += (residualMs - this.smoothedResidualMs) * smoothingAlpha;
      const adjustment = clamp(
        ((this.smoothedResidualMs - TARGET_MS) / TARGET_MS) * SPEED_RANGE,
        -SPEED_RANGE,
        SPEED_RANGE,
      );
      const step = baseStep * (1 + adjustment);
      const position = Math.floor(this.cursor);
      const fraction = this.cursor - position;
      const current = position % FRAME_CAPACITY;
      const next = (position + 1) % FRAME_CAPACITY;
      const leftCurrent = this.left[current]!;
      const rightCurrent = this.right[current]!;
      leftOut[index] = leftCurrent + (this.left[next]! - leftCurrent) * fraction;
      rightOut[index] = rightCurrent + (this.right[next]! - rightCurrent) * fraction;

      this.cursor += step;
      if (this.cursor > this.endPosition) this.cursor = this.endPosition;
      this.reportPlayedBlocks(onBlockPlayed);
    }

    this.compactConsumed();
  }

  bufferedMs(): number {
    if (this.inputSampleRate <= 0) return 0;
    return ((this.endPosition - this.cursor) / this.inputSampleRate) * 1000;
  }

  hasBufferedAudio(): boolean {
    return this.endPosition > this.cursor;
  }

  private reset(): void {
    this.metadataHead = 0;
    this.metadataCount = 0;
    this.inputSampleRate = 0;
    this.basePosition = 0;
    this.endPosition = 0;
    this.cursor = 0;
    this.playing = false;
    this.smoothedResidualMs = TARGET_MS;
  }

  private enforceOverrunLimit(): void {
    if (this.bufferedMs() <= MAX_MS) return;
    const targetFrames = Math.round((TARGET_MS / 1000) * this.inputSampleRate);
    this.dropBefore(this.endPosition - targetFrames);
  }

  private dropBefore(position: number): void {
    if (position <= this.basePosition) return;
    this.basePosition = Math.min(position, this.endPosition);
    if (this.cursor < this.basePosition) this.cursor = this.basePosition;
    while (this.metadataCount > 0) {
      const head = this.metadataHead;
      if (this.blockEnds[head]! > this.basePosition) break;
      this.metadataHead = (this.metadataHead + 1) % BLOCK_CAPACITY;
      this.metadataCount -= 1;
    }
  }

  private compactConsumed(): void {
    if (!this.playing) return;
    const nextBase = Math.min(this.endPosition, Math.floor(this.cursor));
    if (nextBase > this.basePosition) this.basePosition = nextBase;
  }

  private pushMetadata(end: number, clockGeneration: number, audioClockSample: number): void {
    if (this.metadataCount === BLOCK_CAPACITY) {
      throw new Error('playout block metadata capacity was exceeded');
    }
    const index = (this.metadataHead + this.metadataCount) % BLOCK_CAPACITY;
    this.blockEnds[index] = end;
    this.blockGenerations[index] = clockGeneration >>> 0;
    this.blockClocks[index] = audioClockSample;
    this.metadataCount += 1;
  }

  private reportPlayedBlocks(onBlockPlayed?: BlockPlayed): void {
    while (this.metadataCount > 0) {
      const index = this.metadataHead;
      if (this.blockEnds[index]! > this.cursor) break;
      const clockGeneration = this.blockGenerations[index]!;
      const audioClockSample = this.blockClocks[index]!;
      this.metadataHead = (this.metadataHead + 1) % BLOCK_CAPACITY;
      this.metadataCount -= 1;
      onBlockPlayed?.(clockGeneration, audioClockSample);
    }
  }
}

function clamp(value: number, min: number, max: number): number {
  return Math.min(max, Math.max(min, value));
}
