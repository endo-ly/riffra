const OUTPUT_BLOCK_HEADER_BYTES = 16;

const OUTPUT_SAMPLE_FRAME_BYTES = 4;
const OUTPUT_REPLACED_REASON = 1;
const SAMPLE_SCALE = 1 / 32_768;

interface OutputBlockFrame {
  readonly kind: 'block';
  readonly sampleRate: number;
  readonly clockGeneration: number;
  readonly audioClockSample: number;
  readonly left: Float32Array;
  readonly right: Float32Array;
}

type OutputFrame =
  { readonly kind: 'keepalive' } | { readonly kind: 'replaced' } | OutputBlockFrame;

class OutputFrameError extends Error {
  constructor(message: string) {
    super(message);
    this.name = 'OutputFrameError';
  }
}

/** Decodes one binary Host output frame according to the local output contract. */
export function decodeOutputFrame(data: ArrayBuffer): OutputFrame {
  if (data.byteLength === 0) return { kind: 'keepalive' };
  if (data.byteLength === 1) {
    const reason = new Uint8Array(data)[0]!;
    if (reason === OUTPUT_REPLACED_REASON) return { kind: 'replaced' };
    throw new OutputFrameError(`Host output stream ended with unknown reason ${reason}.`);
  }
  if (
    data.byteLength < OUTPUT_BLOCK_HEADER_BYTES ||
    (data.byteLength - OUTPUT_BLOCK_HEADER_BYTES) % OUTPUT_SAMPLE_FRAME_BYTES !== 0
  ) {
    throw new OutputFrameError('Host output sent an unreadable block.');
  }
  const view = new DataView(data);
  const sampleRate = view.getUint32(0, true);
  const clockGeneration = view.getUint32(4, true);
  const audioClockSample = Number(view.getBigUint64(8, true));
  if (sampleRate === 0) {
    throw new OutputFrameError('Host output reported a zero sample rate.');
  }
  const frames = (data.byteLength - OUTPUT_BLOCK_HEADER_BYTES) / OUTPUT_SAMPLE_FRAME_BYTES;
  const left = new Float32Array(frames);
  const right = new Float32Array(frames);
  let offset = OUTPUT_BLOCK_HEADER_BYTES;
  for (let index = 0; index < frames; index += 1) {
    left[index] = view.getInt16(offset, true) * SAMPLE_SCALE;
    right[index] = view.getInt16(offset + 2, true) * SAMPLE_SCALE;
    offset += OUTPUT_SAMPLE_FRAME_BYTES;
  }
  return { kind: 'block', sampleRate, clockGeneration, audioClockSample, left, right };
}
