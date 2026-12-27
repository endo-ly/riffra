import { describe, expect, it } from 'vitest';
import {
  fitTimeWidth,
  followPlayhead,
  pinchView,
  type FollowInput,
} from '@/mobile/model/timeline-view';

describe('fitTimeWidth', () => {
  it('opens no thinner than two pixels per quarter note, yet narrows to the whole song', () => {
    expect(fitTimeWidth(412, 100)).toEqual({ opening: 4, narrowest: 2 });
    expect(fitTimeWidth(412, 1000)).toEqual({ opening: 2, narrowest: 0.4 });
  });
});

describe('pinchView', () => {
  const start = { scrollLeft: 300, pixelsPerQuarter: 10 };
  const quarterAt = (view: typeof start, x: number) =>
    (view.scrollLeft + x) / view.pixelsPerQuarter;

  it.each([
    ['widening', 250, 25],
    ['widening past the limit', 5000, 96],
    ['narrowing', 80, 8],
    ['narrowing past the limit', 1, 5],
  ])('keeps the time between the fingers while %s', (_, distance, pixelsPerQuarter) => {
    // Act: the fingers also move sideways, from 100 to 60.
    const view = pinchView(start, { centerX: 100, distance: 100 }, { centerX: 60, distance }, 5);

    // Assert
    expect(view.pixelsPerQuarter).toBe(pixelsPerQuarter);
    expect(quarterAt(view, 60)).toBeCloseTo(quarterAt(start, 100));
  });
});

describe('followPlayhead', () => {
  const follow = (input: Partial<FollowInput>) =>
    followPlayhead({
      playheadX: 0,
      scrollLeft: 1000,
      laneWidth: 200,
      maxScrollLeft: 5000,
      released: false,
      ...input,
    });

  it('turns the page once the playhead is within the last fifth, and back when it loops', () => {
    expect(follow({ playheadX: 1159 }).scrollLeft).toBeNull();
    expect(follow({ playheadX: 1160 }).scrollLeft).toBe(1160);
    expect(follow({ playheadX: 400 }).scrollLeft).toBe(400);
  });

  it('rests at the end of the song instead of scrolling every frame', () => {
    expect(follow({ playheadX: 5190, scrollLeft: 5000 }).scrollLeft).toBeNull();
  });

  it('leaves a view the user moved away alone until the playhead is back in it', () => {
    expect(follow({ playheadX: 1300, released: true })).toEqual({
      released: true,
      scrollLeft: null,
    });
    expect(follow({ playheadX: 1050, released: true }).released).toBe(false);
  });
});
