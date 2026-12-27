// @vitest-environment jsdom

import { afterEach, describe, expect, it } from 'vitest';
import { AuditionPlayer, type AuditionPlayerError } from '@/companion/audition-player';
import { installAudioStub, prepareAudio } from './audio-stub';

let restoreAudio: (() => void) | null = null;

afterEach(() => {
  restoreAudio?.();
  restoreAudio = null;
});

describe('AuditionPlayer', () => {
  it('reports a rejected play request and stays ready to play again', async () => {
    // Arrange
    const audio = installAudioStub();
    restoreAudio = audio.restore;
    const errors: AuditionPlayerError[] = [];
    const player = new AuditionPlayer({ onError: (error) => errors.push(error) });
    const [a] = audio.elements;
    prepareAudio(a!, 30);
    audio.play.mockRejectedValueOnce(new Error('NotAllowedError'));
    player.setSource('a', '/a.wav');
    a!.dispatchEvent(new Event('loadedmetadata'));

    // Act: the first play is refused without a fresh user gesture.
    player.play();
    await Promise.resolve();
    await Promise.resolve();

    // Assert
    expect(errors).toHaveLength(1);
    expect(errors[0]).toMatchObject({ kind: 'play', slot: 'a', url: '/a.wav' });
    expect(player.getSnapshot()).toMatchObject({ url: '/a.wav', playing: false });

    // Act: a second press plays the same loaded source without another render.
    player.play();

    // Assert
    expect(player.getSnapshot().playing).toBe(true);
    expect(audio.play).toHaveBeenCalledTimes(2);
    player.destroy();
  });

  it('releases both audio elements and subscriptions when destroyed', () => {
    // Arrange
    const audio = installAudioStub();
    restoreAudio = audio.restore;
    const player = new AuditionPlayer();
    const [a, b] = audio.elements;
    prepareAudio(a!, 30);
    player.setSource('a', '/a.wav');
    player.setSource('b', '/b.wav');
    let notifications = 0;
    player.subscribe(() => {
      notifications += 1;
    });

    // Act
    player.destroy();
    const before = notifications;
    a!.dispatchEvent(new Event('loadedmetadata'));

    // Assert
    expect(a!.getAttribute('src')).toBeNull();
    expect(b!.getAttribute('src')).toBeNull();
    expect(notifications).toBe(before);
  });
});
