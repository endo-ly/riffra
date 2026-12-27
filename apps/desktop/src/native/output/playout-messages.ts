export interface PlaybackBlockMessage {
  type: 'block';
  left: Float32Array;
  right: Float32Array;
  sampleRate: number;
  clockGeneration: number;
  audioClockSample: number;
}

export interface PlaybackClockMessage {
  type: 'clock';
  clockGeneration: number;
  audioClockSample: number;
}

export interface PlaybackBufferedMessage {
  type: 'buffered';
  buffered: boolean;
}

export type PlaybackToWorkletMessage = PlaybackBlockMessage;
export type PlaybackFromWorkletMessage = PlaybackClockMessage | PlaybackBufferedMessage;
