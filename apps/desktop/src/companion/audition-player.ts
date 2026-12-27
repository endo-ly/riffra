export type AuditionSlot = 'a' | 'b';

export interface AuditionPlayerSnapshot {
  readonly active: AuditionSlot;
  readonly url: string | null;
  readonly playing: boolean;
  readonly position: number;
  readonly duration: number;
}

export interface AuditionPlayerError {
  readonly kind: 'load' | 'play';
  readonly slot: AuditionSlot;
  readonly url: string;
  readonly cause: unknown;
  /** Whether the failed load was meant to play, so a retry can resume playback. */
  readonly resume: boolean;
}

interface SourceSlot {
  readonly audio: HTMLAudioElement;
  url: string | null;
  failed: boolean;
  ready: boolean;
  duration: number;
  position: number;
  pendingSeek: number | null;
}

function finiteDuration(value: number): number {
  return Number.isFinite(value) && value > 0 ? value : 0;
}

function clampPosition(value: number, duration: number): number {
  if (!Number.isFinite(value) || value < 0) return 0;
  return duration > 0 ? Math.min(value, duration) : value;
}

function sameSnapshot(left: AuditionPlayerSnapshot, right: AuditionPlayerSnapshot): boolean {
  return (
    left.active === right.active &&
    left.url === right.url &&
    left.playing === right.playing &&
    left.position === right.position &&
    left.duration === right.duration
  );
}

/**
 * Plays audition files through two audio elements and reports what they do.
 * It knows only URLs and seconds, not which Host or version produced them.
 */
export class AuditionPlayer {
  private readonly slots: Record<AuditionSlot, SourceSlot>;
  private readonly listeners = new Set<() => void>();
  private readonly cleanup: (() => void)[] = [];
  private readonly onError: ((error: AuditionPlayerError) => void) | undefined;
  private activeSlot: AuditionSlot = 'a';
  private playing = false;
  private playSerial = 0;
  private snapshot: AuditionPlayerSnapshot;

  constructor(options: { onError?: (error: AuditionPlayerError) => void } = {}) {
    this.onError = options.onError;
    this.snapshot = {
      active: 'a',
      url: null,
      playing: false,
      position: 0,
      duration: 0,
    };
    this.slots = {
      a: this.createSlot('a'),
      b: this.createSlot('b'),
    };
  }

  readonly subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };

  readonly getSnapshot = (): AuditionPlayerSnapshot => this.snapshot;

  /** Replaces the file in one slot at the given second without changing the other slot. */
  setSource(slotName: AuditionSlot, url: string | null, position = 0): void {
    const slot = this.slots[slotName];
    if (slot.url === url) return;
    if (this.activeSlot === slotName) {
      this.playSerial += 1;
      this.playing = false;
    }
    if (slot.url !== null) slot.audio.pause();
    slot.url = url;
    slot.failed = false;
    slot.ready = false;
    slot.duration = 0;
    const nextPosition = url !== null && this.activeSlot === slotName ? Math.max(0, position) : 0;
    slot.position = nextPosition;
    slot.pendingSeek = nextPosition > 0 ? nextPosition : null;
    slot.audio.removeAttribute('src');
    if (url !== null) slot.audio.src = url;
    slot.audio.load();
    if (url !== null && nextPosition > 0) slot.audio.currentTime = nextPosition;
    this.publish();
  }

  /** Makes the other slot audible at the same second, ending at the shorter duration. */
  selectSlot(slotName: AuditionSlot): void {
    if (slotName === this.activeSlot) return;
    const previous = this.slots[this.activeSlot];
    const target = this.slots[slotName];
    const wasPlaying = this.playing && previous.url !== null;
    const position = previous.position;
    this.playSerial += 1;
    this.playing = false;
    if (previous.url !== null) previous.audio.pause();
    this.activeSlot = slotName;
    const seekTo = clampPosition(position, target.duration);
    target.position = seekTo;
    if (target.url === null) {
      target.pendingSeek = null;
      this.publish();
      return;
    }
    if (target.ready) {
      target.pendingSeek = null;
      target.audio.currentTime = seekTo;
    } else {
      target.pendingSeek = seekTo;
      if (seekTo > 0) target.audio.currentTime = seekTo;
    }
    this.publish();
    if (target.failed) {
      this.reportLoadError(slotName, target, wasPlaying);
      return;
    }
    if (wasPlaying) this.attemptPlay(slotName);
  }

  play(): void {
    const slotName = this.activeSlot;
    const slot = this.slots[slotName];
    if (slot.url === null) return;
    if (slot.failed) {
      this.reportLoadError(slotName, slot, true);
      return;
    }
    this.attemptPlay(slotName);
  }

  pause(): void {
    const slot = this.slots[this.activeSlot];
    this.playSerial += 1;
    if (slot.url !== null) slot.audio.pause();
    if (!this.playing) return;
    this.playing = false;
    this.publish();
  }

  seek(seconds: number): void {
    const slot = this.slots[this.activeSlot];
    if (slot.url === null) return;
    const target = clampPosition(seconds, slot.duration);
    slot.position = target;
    if (slot.ready) {
      slot.pendingSeek = null;
      slot.audio.currentTime = target;
    } else {
      slot.pendingSeek = target;
    }
    this.publish();
  }

  /** Releases both audio elements and their listeners. */
  destroy(): void {
    this.playSerial += 1;
    for (const stop of this.cleanup.splice(0)) stop();
    for (const slot of Object.values(this.slots)) {
      slot.audio.pause();
      slot.audio.removeAttribute('src');
      slot.url = null;
      slot.failed = false;
      slot.ready = false;
      slot.duration = 0;
      slot.position = 0;
      slot.pendingSeek = null;
      slot.audio.load();
    }
  }

  private createSlot(slotName: AuditionSlot): SourceSlot {
    const audio = document.createElement('audio');
    audio.preload = 'auto';
    const slot: SourceSlot = {
      audio,
      url: null,
      failed: false,
      ready: false,
      duration: 0,
      position: 0,
      pendingSeek: null,
    };
    const on = <E extends Event>(event: string, handler: (event: E) => void) => {
      audio.addEventListener(event, handler as EventListener);
      this.cleanup.push(() => audio.removeEventListener(event, handler as EventListener));
    };
    const active = () => this.activeSlot === slotName;
    on('loadedmetadata', () => {
      slot.ready = true;
      slot.duration = finiteDuration(audio.duration);
      if (slot.pendingSeek !== null) {
        const target = clampPosition(slot.pendingSeek, slot.duration);
        slot.pendingSeek = null;
        slot.position = target;
        audio.currentTime = target;
      } else {
        slot.position = clampPosition(audio.currentTime, slot.duration);
      }
      if (active()) this.publish();
    });
    on('durationchange', () => {
      slot.duration = finiteDuration(audio.duration);
      slot.position = clampPosition(slot.position, slot.duration);
      if (active()) this.publish();
    });
    on('timeupdate', () => {
      slot.position = clampPosition(audio.currentTime, slot.duration);
      if (active()) this.publish();
    });
    on('play', () => {
      if (!active()) return;
      this.playing = true;
      this.publish();
    });
    on('pause', () => {
      if (!active() || !this.playing) return;
      this.playing = false;
      this.publish();
    });
    on('ended', () => {
      if (!active()) return;
      this.playSerial += 1;
      this.playing = false;
      slot.position = slot.duration;
      this.publish();
    });
    on('error', () => {
      if (slot.failed) return;
      slot.failed = true;
      if (!active()) return;
      const resume = this.playing;
      slot.position = clampPosition(audio.currentTime, slot.duration);
      this.playSerial += 1;
      this.playing = false;
      this.publish();
      this.reportLoadError(slotName, slot, resume);
    });
    return slot;
  }

  private attemptPlay(slotName: AuditionSlot): void {
    const slot = this.slots[slotName];
    if (slot.url === null) return;
    const playId = ++this.playSerial;
    this.playing = true;
    this.publish();
    void slot.audio.play().then(
      () => {
        if (playId !== this.playSerial || this.activeSlot !== slotName) return;
        if (slot.url === null) return;
        this.playing = true;
        this.publish();
      },
      (cause: unknown) => this.handlePlayFailure(slotName, playId, cause),
    );
  }

  private handlePlayFailure(slotName: AuditionSlot, playId: number, cause: unknown): void {
    if (playId !== this.playSerial || this.activeSlot !== slotName) return;
    const slot = this.slots[slotName];
    this.playing = false;
    this.publish();
    if (slot.url !== null) {
      this.onError?.({ kind: 'play', slot: slotName, url: slot.url, cause, resume: false });
    }
  }

  private reportLoadError(slotName: AuditionSlot, slot: SourceSlot, resume: boolean): void {
    if (slot.url === null) return;
    this.onError?.({
      kind: 'load',
      slot: slotName,
      url: slot.url,
      cause: slot.audio.error?.message,
      resume,
    });
  }

  private publish(): void {
    const slot = this.slots[this.activeSlot];
    const next: AuditionPlayerSnapshot = {
      active: this.activeSlot,
      url: slot.url,
      playing: this.playing && slot.url !== null,
      position: slot.position,
      duration: slot.duration,
    };
    if (sameSnapshot(next, this.snapshot)) return;
    this.snapshot = next;
    for (const listener of [...this.listeners]) listener();
  }
}
