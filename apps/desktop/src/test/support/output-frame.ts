const OUTPUT_BLOCK_HEADER_BYTES = 16;
const OUTPUT_SAMPLE_FRAME_BYTES = 4;
const OUTPUT_REPLACED_REASON = 1;

interface EncodedOutputBlock {
  readonly kind: 'block';
  readonly sampleRate: number;
  readonly clockGeneration: number;
  readonly audioClockSample: number;
  readonly left: Int16Array;
  readonly right: Int16Array;
}

export type EncodableOutputFrame =
  { readonly kind: 'keepalive' } | { readonly kind: 'replaced' } | EncodedOutputBlock;

/** Encodes one frame in the binary Host output contract for tests. */
export function encodeOutputFrame(frame: EncodableOutputFrame): ArrayBuffer {
  if (frame.kind === 'keepalive') return new ArrayBuffer(0);
  if (frame.kind === 'replaced') {
    return new Uint8Array([OUTPUT_REPLACED_REASON]).buffer;
  }
  if (frame.left.length !== frame.right.length) {
    throw new RangeError('Output block channels must have the same number of frames.');
  }
  const buffer = new ArrayBuffer(
    OUTPUT_BLOCK_HEADER_BYTES + frame.left.length * OUTPUT_SAMPLE_FRAME_BYTES,
  );
  const view = new DataView(buffer);
  view.setUint32(0, frame.sampleRate, true);
  view.setUint32(4, frame.clockGeneration, true);
  view.setBigUint64(8, BigInt(frame.audioClockSample), true);
  let offset = OUTPUT_BLOCK_HEADER_BYTES;
  for (let index = 0; index < frame.left.length; index += 1) {
    view.setInt16(offset, frame.left[index]!, true);
    view.setInt16(offset + 2, frame.right[index]!, true);
    offset += OUTPUT_SAMPLE_FRAME_BYTES;
  }
  return buffer;
}
