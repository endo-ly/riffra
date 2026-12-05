import { expect, it } from 'vitest';
import { DEFAULT_BUS_WORK, DEFAULT_TRACK_WORK } from '@/model/work';
import { canonicalState, defaultSession, defaultWork } from '@/native/preview/fixtures';
import { createFakeNativeApi } from '@/test/support/fake-native-api';
import { createTestSessionStore } from '@/test/support/session-provider';
import { selectBusWork, selectTrackColor, selectTrackWork } from '@/session/selectors';
import { TRACK_COLOR_PALETTE } from '@/model/track-color';

function storeWith(work = defaultWork()) {
  const session = defaultSession();
  for (const id of ['track:first', 'track:second']) {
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
  return createTestSessionStore(api).getState();
}

it('reads the work state of a Track or Bus, and the default when it has no entry', () => {
  // Arrange
  const work = defaultWork();
  work.tracks['track:first'] = { ...DEFAULT_TRACK_WORK, muted: true };
  work.buses['bus:group'] = { ...DEFAULT_BUS_WORK, solo: true };
  const state = storeWith(work);

  // Act and assert
  expect(selectTrackWork(state, 'track:first').muted).toBe(true);
  expect(selectTrackWork(state, 'track:second')).toBe(DEFAULT_TRACK_WORK);
  expect(selectBusWork(state, 'bus:group').solo).toBe(true);
  expect(selectBusWork(state, 'bus:other')).toBe(DEFAULT_BUS_WORK);
});

it('colors a Track by its own color, otherwise by its position in the palette', () => {
  // Arrange
  const work = defaultWork();
  work.tracks['track:first'] = { ...DEFAULT_TRACK_WORK, color: '#123456' };
  const state = storeWith(work);

  // Act and assert
  expect(selectTrackColor(state, 'track:first')).toBe('#123456');
  expect(selectTrackColor(state, 'track:second')).toBe(TRACK_COLOR_PALETTE[1]);
});
