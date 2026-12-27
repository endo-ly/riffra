import { vi } from 'vitest';

/** Replaces the HTML audio side effects jsdom does not implement and captures created elements. */
export function installAudioStub() {
  const elements: HTMLAudioElement[] = [];
  const originalCreate = document.createElement.bind(document);
  const create = vi.spyOn(document, 'createElement').mockImplementation(((
    tagName: string,
    options?: ElementCreationOptions,
  ) => {
    const element = originalCreate(tagName, options);
    if (String(tagName).toLowerCase() === 'audio') elements.push(element as HTMLAudioElement);
    return element;
  }) as typeof document.createElement);
  const play = vi.spyOn(HTMLMediaElement.prototype, 'play').mockResolvedValue(undefined);
  const pause = vi.spyOn(HTMLMediaElement.prototype, 'pause').mockImplementation(() => undefined);
  const load = vi.spyOn(HTMLMediaElement.prototype, 'load').mockImplementation(() => undefined);
  return {
    elements,
    play,
    pause,
    restore() {
      create.mockRestore();
      play.mockRestore();
      pause.mockRestore();
      load.mockRestore();
    },
  };
}

/** Gives one audio element the media properties jsdom does not implement. */
export function prepareAudio(element: HTMLAudioElement, duration: number) {
  let time = 0;
  Object.defineProperty(element, 'duration', { configurable: true, get: () => duration });
  Object.defineProperty(element, 'currentTime', {
    configurable: true,
    get: () => time,
    set: (value: number) => {
      time = value;
    },
  });
}
