import { describe, expect, it } from 'vitest';
import { PlayoutBuffer } from '@/native/output/playout-buffer';

const RATE = 4800;
const BLOCK_FRAMES = 96;
const QUANTUM = 128;

function block(value: number, frames = BLOCK_FRAMES): [Float32Array, Float32Array] {
  const left = new Float32Array(frames);
  const right = new Float32Array(frames);
  left.fill(value);
  right.fill(value);
  return [left, right];
}

describe('PlayoutBuffer', () => {
  it('keeps the residual bounded under a 0.1 percent clock difference for 30 minutes', () => {
    const totalFrames = 30 * 60 * RATE;
    for (const drift of [0.001, -0.001]) {
      // Arrange
      const buffer = new PlayoutBuffer(RATE);
      const [left, right] = block(0.25);
      const outLeft = new Float32Array(QUANTUM);
      const outRight = new Float32Array(QUANTUM);
      let producedFrames = 0;
      let minimum = Number.POSITIVE_INFINITY;
      let maximum = Number.NEGATIVE_INFINITY;

      // Act
      for (let rendered = 0; rendered < totalFrames; rendered += QUANTUM) {
        const frames = Math.min(QUANTUM, totalFrames - rendered);
        const target = Math.floor(((rendered + frames) / RATE) * RATE * (1 + drift));
        while (producedFrames + BLOCK_FRAMES <= target) {
          producedFrames += BLOCK_FRAMES;
          buffer.pushBlock(left, right, RATE, 1, producedFrames);
        }
        buffer.render(outLeft, outRight, frames);
        if (rendered > RATE * 10) {
          const residual = buffer.bufferedMs();
          minimum = Math.min(minimum, residual);
          maximum = Math.max(maximum, residual);
        }
      }

      // Assert
      expect(minimum).toBeGreaterThan(60);
      expect(maximum).toBeLessThan(220);
    }
  });

  it('recovers from underrun and overrun', () => {
    // Arrange
    const buffer = new PlayoutBuffer(RATE);
    const [left, right] = block(0.5);
    const outLeft = new Float32Array(QUANTUM);
    const outRight = new Float32Array(QUANTUM);
    const played: number[] = [];
    const render = () =>
      buffer.render(outLeft, outRight, QUANTUM, (_generation, clockSample) => {
        played.push(clockSample);
      });
    let clock = 0;
    const push = (target: PlayoutBuffer = buffer) => {
      clock += BLOCK_FRAMES;
      target.pushBlock(left, right, RATE, 1, clock);
    };

    // Act and assert: below the start threshold nothing is played but the audio stays buffered.
    for (let index = 0; index < 3; index += 1) push();
    render();
    expect(outLeft.every((sample) => sample === 0)).toBe(true);
    expect(buffer.hasBufferedAudio()).toBe(true);

    // Act and assert: reaching the start threshold begins playback.
    for (let index = 0; index < 3; index += 1) push();
    render();
    expect(outLeft.some((sample) => Math.abs(sample) > 0.1)).toBe(true);

    // Act and assert: consuming without input falls to silence and finishes the last block.
    for (let index = 0; index < 6; index += 1) render();
    expect(outLeft.every((sample) => sample === 0)).toBe(true);
    expect(buffer.hasBufferedAudio()).toBe(false);
    expect(played.at(-1)).toBe(clock);
    expect(buffer.bufferedMs()).toBe(0);

    for (let index = 0; index < 6; index += 1) push();
    render();
    expect(outLeft.some((sample) => Math.abs(sample) > 0.1)).toBe(true);

    // Act and assert: a burst beyond the upper limit is trimmed to the target.
    const overfull = new PlayoutBuffer(RATE);
    let overClock = 0;
    for (let index = 0; index < 21; index += 1) {
      overClock += BLOCK_FRAMES;
      overfull.pushBlock(left, right, RATE, 1, overClock);
    }
    expect(overfull.bufferedMs()).toBeGreaterThan(100);
    expect(overfull.bufferedMs()).toBeLessThan(140);
    overfull.render(outLeft, outRight, QUANTUM);
    expect(outLeft.some((sample) => Math.abs(sample) > 0.1)).toBe(true);
  });
});
