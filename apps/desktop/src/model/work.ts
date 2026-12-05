import type { BusWork, TrackWork } from './generated';

/** Work state of a Track that has no entry; equals `TrackWork::default()` in Rust. */
export const DEFAULT_TRACK_WORK: TrackWork = {
  muted: false,
  solo: false,
  armed: false,
  monitoring: 'off',
  midiInput: {},
};

/** Work state of a Bus that has no entry; equals `BusWork::default()` in Rust. */
export const DEFAULT_BUS_WORK: BusWork = { muted: false, solo: false };
