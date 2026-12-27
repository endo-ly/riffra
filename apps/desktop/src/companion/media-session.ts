import type { AuditionPlayer } from './audition-player';

export interface MediaSessionTrack {
  readonly title: string;
  readonly version: string;
}

const ACTIONS: MediaSessionAction[] = [
  'play',
  'pause',
  'stop',
  'seekto',
  'seekbackward',
  'seekforward',
];

export class MediaSessionBinding {
  private readonly player: AuditionPlayer;
  private readonly media: MediaSession | null;
  private readonly unsubscribe: () => void;
  private trackKey = '';

  constructor(player: AuditionPlayer) {
    this.player = player;
    this.media = 'mediaSession' in navigator ? navigator.mediaSession : null;
    if (!this.media) {
      this.unsubscribe = () => undefined;
      return;
    }
    this.media.setActionHandler('play', () => this.player.play());
    this.media.setActionHandler('pause', () => this.player.pause());
    this.media.setActionHandler('stop', () => {
      this.player.pause();
      this.player.seek(0);
    });
    this.media.setActionHandler('seekto', (details) => {
      if (typeof details.seekTime === 'number') this.player.seek(details.seekTime);
    });
    this.media.setActionHandler('seekbackward', (details) => {
      this.player.seek(this.player.getSnapshot().position - (details.seekOffset ?? 10));
    });
    this.media.setActionHandler('seekforward', (details) => {
      this.player.seek(this.player.getSnapshot().position + (details.seekOffset ?? 10));
    });
    this.unsubscribe = player.subscribe(() => this.update());
    this.update();
  }

  setTrack(track: MediaSessionTrack | null): void {
    const key = track ? `${track.title}\u0000${track.version}` : '';
    if (key === this.trackKey) return;
    this.trackKey = key;
    if (!this.media) return;
    this.media.metadata = track
      ? new MediaMetadata({ title: track.title, artist: track.version })
      : null;
  }

  destroy(): void {
    this.unsubscribe();
    if (!this.media) return;
    for (const action of ACTIONS) this.media.setActionHandler(action, null);
    this.media.metadata = null;
    this.media.playbackState = 'none';
  }

  private update(): void {
    if (!this.media) return;
    const snapshot = this.player.getSnapshot();
    this.media.playbackState =
      snapshot.url === null ? 'none' : snapshot.playing ? 'playing' : 'paused';
    if (snapshot.duration <= 0) return;
    this.media.setPositionState({
      duration: snapshot.duration,
      playbackRate: 1,
      position: Math.min(Math.max(snapshot.position, 0), snapshot.duration),
    });
  }
}
