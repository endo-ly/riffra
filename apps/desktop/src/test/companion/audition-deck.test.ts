// @vitest-environment jsdom

import { afterEach, describe, expect, it, vi } from 'vitest';
import type { AuditionVersion } from '@/companion/model/audition';
import { AuditionDeck } from '@/companion/audition-deck';
import { notify } from '@/shared/notify';
import { installAudioStub, prepareAudio } from './audio-stub';

let restoreAudio: (() => void) | null = null;

afterEach(() => {
  restoreAudio?.();
  restoreAudio = null;
  vi.restoreAllMocks();
});

function deferred<T>() {
  let resolve: (value: T) => void = () => undefined;
  const promise = new Promise<T>((done) => {
    resolve = done;
  });
  return { promise, resolve };
}

async function flush(turns = 6) {
  for (let index = 0; index < turns; index += 1) await Promise.resolve();
}

const HOST = {
  projectId: 'project-1',
  head: 2,
  sequence: 0,
  connected: true,
  projectName: 'Song',
};

function setup(renderAudition: (revision: AuditionVersion) => Promise<string | null>) {
  const audio = installAudioStub();
  restoreAudio = audio.restore;
  const deck = new AuditionDeck({ renderAudition: (revision) => renderAudition(revision) });
  const [a, b] = audio.elements;
  prepareAudio(a!, 120);
  prepareAudio(b!, 120);
  deck.setHost(HOST);
  return { audio, deck, a: a!, b: b! };
}

describe('AuditionDeck', () => {
  it('keeps the playback second when switching to an unrendered version and starts its render immediately', async () => {
    // Arrange
    const calls: AuditionVersion[] = [];
    const first = deferred<string | null>();
    const { audio, deck, a, b } = setup((revision) => {
      calls.push(revision);
      if (calls.length === 1) return first.promise;
      return Promise.resolve('job-b');
    });
    deck.togglePlayback();
    first.resolve('job-a');
    await flush();
    a.dispatchEvent(new Event('loadedmetadata'));
    deck.seek(70);
    expect(deck.getSnapshot().player).toMatchObject({
      active: 'a',
      position: 70,
      playing: true,
    });

    // Act: switch to B while A is playing, before B has a rendered file.
    deck.selectVersion('b', 1);
    deck.selectSlot('b');

    // Assert: B keeps the second and starts rendering on its own.
    expect(deck.getSnapshot().player).toMatchObject({
      active: 'b',
      position: 70,
      playing: false,
    });
    expect(calls).toEqual(['head', 1]);

    // Act: B's render completes.
    await flush();
    b.dispatchEvent(new Event('loadedmetadata'));

    // Assert: B starts at the kept second.
    expect(deck.getSnapshot().player).toMatchObject({
      active: 'b',
      position: 70,
      playing: true,
    });
    expect(deck.getSnapshot().player.url).toContain(encodeURIComponent('job-b'));
    expect(audio.play).toHaveBeenCalledTimes(2);
    deck.destroy();
  });

  it('carries a paused position to an unrendered version and plays from it after the render', async () => {
    // Arrange
    const calls: AuditionVersion[] = [];
    const retry = deferred<string | null>();
    const { deck, a, b } = setup((revision) => {
      calls.push(revision);
      if (calls.length === 1) return Promise.resolve('job-a');
      return retry.promise;
    });
    deck.togglePlayback();
    await flush();
    a.dispatchEvent(new Event('loadedmetadata'));
    deck.seek(45);
    deck.togglePlayback();
    expect(deck.getSnapshot().player).toMatchObject({ position: 45, playing: false });

    // Act
    deck.selectVersion('b', 1);
    deck.selectSlot('b');

    // Assert
    expect(deck.getSnapshot().player).toMatchObject({
      active: 'b',
      position: 45,
      playing: false,
    });
    expect(calls).toEqual(['head']);

    // Act
    deck.togglePlayback();
    expect(calls).toEqual(['head', 1]);
    retry.resolve('job-b');
    await flush();
    b.dispatchEvent(new Event('loadedmetadata'));

    // Assert
    expect(deck.getSnapshot().player).toMatchObject({
      active: 'b',
      position: 45,
      playing: true,
    });
    deck.destroy();
  });

  it('retries a failed audio file once at the same second and then reports the failure', async () => {
    // Arrange
    const calls: AuditionVersion[] = [];
    const retry = deferred<string | null>();
    const errorSpy = vi.spyOn(notify, 'error');
    const { audio, deck, a } = setup((revision) => {
      calls.push(revision);
      if (calls.length === 1) return Promise.resolve('job-a');
      if (calls.length === 2) return retry.promise;
      return Promise.resolve('job-c');
    });
    deck.togglePlayback();
    await flush();
    a.dispatchEvent(new Event('loadedmetadata'));
    deck.seek(45);
    expect(deck.getSnapshot().player).toMatchObject({
      active: 'a',
      position: 45,
      playing: true,
    });

    // Act: the first audio load fails.
    a.dispatchEvent(new Event('error'));
    await flush();

    // Assert: one render is requested again and the position stays.
    expect(calls).toEqual(['head', 'head']);
    expect(deck.getSnapshot().player.position).toBe(45);

    // Act: the retry completes.
    retry.resolve('job-b');
    await flush();

    // Assert: playback resumes at the kept second.
    expect(deck.getSnapshot().player).toMatchObject({
      position: 45,
      playing: true,
    });
    expect(audio.play).toHaveBeenCalledTimes(2);

    // Act: the retried file also fails.
    a.dispatchEvent(new Event('error'));

    // Assert: there is no second retry.
    expect(calls).toEqual(['head', 'head']);
    expect(deck.getSnapshot().player.url).toBeNull();
    expect(errorSpy).toHaveBeenCalledWith('Audio could not be loaded', expect.anything());
    deck.destroy();
  });
});
