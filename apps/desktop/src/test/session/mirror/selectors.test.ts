import { expect, it } from 'vitest';
import { DEFAULT_BUS_WORK, DEFAULT_TRACK_WORK } from '@/model/work';
import { canonicalState, defaultSession, defaultWork } from '@/native/preview/fixtures';
import { createFakeNativeApi } from '@/test/support/fake-native-api';
import { createTestSession } from '@/test/support/session-provider';
import { asTrackId } from '@/model/ids';
import {
  selectBusWork,
  selectTrackColor,
  selectTrackInaudible,
  selectTrackWork,
} from '@/session/mirror/selectors';
import { TRACK_COLOR_PALETTE } from '@/model/track-color';

const first = asTrackId('track:first');
const second = asTrackId('track:second');

function mirrorWith(work = defaultWork()) {
  const session = defaultSession();
  for (const id of [first, second]) {
    session.arrangement.tracks.push({
      externalAudioSourceTrackIds: [],
      panLaw: 'equalPower',
      id,
      name: id,
      kind: 'audio',
      gainDb: 0,
      pan: 0,
      effects: [],
    });
  }
  const api = createFakeNativeApi({ bootstrapState: { canonical: canonicalState(session, work) } });
  return createTestSession(api).store.getState().mirror;
}

it('reads the work state of a Track or Bus, and the default when it has no entry', () => {
  // Arrange
  const work = defaultWork();
  work.tracks[first] = { ...DEFAULT_TRACK_WORK, muted: true };
  work.buses['bus:group'] = { ...DEFAULT_BUS_WORK, solo: true };
  const state = mirrorWith(work);

  // Act and assert
  expect(selectTrackWork(state, first).muted).toBe(true);
  expect(selectTrackWork(state, second)).toBe(DEFAULT_TRACK_WORK);
  expect(selectBusWork(state, 'bus:group').solo).toBe(true);
  expect(selectBusWork(state, 'bus:other')).toBe(DEFAULT_BUS_WORK);
});

it('marks a Track inaudible when muted or while another Track is soloed', () => {
  // Arrange
  const work = defaultWork();
  work.tracks[first] = { ...DEFAULT_TRACK_WORK, solo: true };
  const state = mirrorWith(work);

  // Act / Assert
  expect(selectTrackInaudible(state, first)).toBe(false);
  expect(selectTrackInaudible(state, second)).toBe(true);

  work.tracks[first] = { ...DEFAULT_TRACK_WORK, muted: true };
  work.tracks[second] = { ...DEFAULT_TRACK_WORK };
  const muted = mirrorWith(work);
  expect(selectTrackInaudible(muted, first)).toBe(true);
  expect(selectTrackInaudible(muted, second)).toBe(false);
});

it('colors a Track by its own color, otherwise by its position in the palette', () => {
  // Arrange
  const work = defaultWork();
  work.tracks[first] = { ...DEFAULT_TRACK_WORK, color: '#123456' };
  const state = mirrorWith(work);

  // Act and assert
  expect(selectTrackColor(state, first)).toBe('#123456');
  expect(selectTrackColor(state, second)).toBe(TRACK_COLOR_PALETTE[1]);
});
