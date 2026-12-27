import { auditionAudioUrl } from '@/native/channel/web-channel';
import { notify } from '@/shared/notify';
import {
  AuditionPlayer,
  type AuditionPlayerError,
  type AuditionPlayerSnapshot,
  type AuditionSlot,
} from './audition-player';
import { MediaSessionBinding } from './media-session';
import { auditionNeedsUpdate, type AuditionVersion, type RenderedAudition } from './model/audition';
import { revisionOptionLabel } from './model/format';

export interface AuditionDeckHost {
  readonly projectId: string | null;
  readonly head: number | null;
  readonly sequence: number;
  readonly connected: boolean;
  readonly projectName: string;
}

export interface AuditionDeckSnapshot {
  readonly versionA: AuditionVersion;
  readonly versionB: AuditionVersion | null;
  readonly activeSlot: AuditionSlot;
  readonly rendering: boolean;
  readonly updateAvailable: boolean;
  readonly head: number | null;
  readonly player: AuditionPlayerSnapshot;
}

export interface AuditionDeckOptions {
  renderAudition(revision: AuditionVersion, signal: AbortSignal): Promise<string | null>;
}

interface RenderRequest {
  readonly slot: AuditionSlot;
  readonly revision: AuditionVersion;
  readonly position: number;
  readonly retry: boolean;
  readonly sequence: number;
  readonly controller: AbortController;
  playAfter: boolean;
}

function sameSnapshot(left: AuditionDeckSnapshot, right: AuditionDeckSnapshot): boolean {
  return (
    left.versionA === right.versionA &&
    left.versionB === right.versionB &&
    left.activeSlot === right.activeSlot &&
    left.rendering === right.rendering &&
    left.updateAvailable === right.updateAvailable &&
    left.head === right.head &&
    left.player === right.player
  );
}

/** Selection, rendered files and playback for the Companion, independent of React. */
export class AuditionDeck {
  readonly player: AuditionPlayer;
  private readonly renderAuditionFile: AuditionDeckOptions['renderAudition'];
  private readonly mediaSession: MediaSessionBinding;
  private readonly listeners = new Set<() => void>();
  private readonly unsubscribePlayer: () => void;
  private host: AuditionDeckHost = {
    projectId: null,
    head: null,
    sequence: 0,
    connected: false,
    projectName: '',
  };
  private selection: { a: AuditionVersion; b: AuditionVersion | null } = { a: 'head', b: null };
  private sources: Record<AuditionSlot, RenderedAudition | null> = { a: null, b: null };
  private renderRequest: RenderRequest | null = null;
  private wasPlaying = false;
  private snapshot: AuditionDeckSnapshot;

  constructor(options: AuditionDeckOptions) {
    this.renderAuditionFile = options.renderAudition;
    this.player = new AuditionPlayer({ onError: (error) => this.handlePlayerError(error) });
    this.mediaSession = new MediaSessionBinding(this.player);
    this.unsubscribePlayer = this.player.subscribe(() => {
      const snapshot = this.player.getSnapshot();
      if (this.wasPlaying && !snapshot.playing && this.renderRequest) {
        this.renderRequest.playAfter = false;
      }
      this.wasPlaying = snapshot.playing;
      this.publish();
    });
    this.snapshot = this.buildSnapshot();
  }

  readonly subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };

  readonly getSnapshot = (): AuditionDeckSnapshot => this.snapshot;

  setHost(next: AuditionDeckHost): void {
    const projectChanged = next.projectId !== this.host.projectId;
    const changed =
      projectChanged ||
      next.head !== this.host.head ||
      next.sequence !== this.host.sequence ||
      next.connected !== this.host.connected ||
      next.projectName !== this.host.projectName;
    if (!changed) return;
    this.host = next;
    if (projectChanged) this.resetProject();
    this.publish();
  }

  selectVersion(slot: AuditionSlot, revision: AuditionVersion | null): void {
    if (slot === 'a' && revision === null) return;
    if (this.selection[slot] === revision) return;
    this.abortRender();
    this.selection = { ...this.selection, [slot]: revision };
    if (slot === 'b' && revision === null && this.player.getSnapshot().active === 'b') {
      this.player.selectSlot('a');
    }
    this.clearSlotSource(slot);
    this.publish();
  }

  compare(a: AuditionVersion, b: AuditionVersion): void {
    this.abortRender();
    this.selection = { a, b };
    this.clearSources();
    if (this.player.getSnapshot().active !== 'b') this.player.selectSlot('b');
    this.publish();
  }

  selectSlot(slot: AuditionSlot): void {
    if (slot === 'b' && this.selection.b === null) return;
    if (this.player.getSnapshot().active === slot) return;
    const wasPlaying = this.player.getSnapshot().playing;
    this.abortRender();
    this.player.selectSlot(slot);
    const after = this.player.getSnapshot();
    const revision = this.selection[slot];
    const source = this.sources[slot];
    if (revision !== null && source === null && wasPlaying && this.host.connected) {
      void this.renderSlot(slot, revision, {
        position: after.position,
        playAfter: true,
        retry: false,
      });
      return;
    }
    this.publish();
  }

  togglePlayback(): void {
    const snapshot = this.player.getSnapshot();
    if (snapshot.playing) {
      this.player.pause();
      return;
    }
    if (this.renderRequest) return;
    const slot = snapshot.active;
    const revision = this.selection[slot];
    if (revision === null) return;
    if (this.sources[slot]) {
      this.player.play();
      return;
    }
    if (!this.host.connected) return;
    void this.renderSlot(slot, revision, {
      position: snapshot.position,
      playAfter: true,
      retry: false,
    });
  }

  updateAudition(): void {
    if (!this.host.connected || this.renderRequest) return;
    const snapshot = this.player.getSnapshot();
    const slot = snapshot.active;
    const revision = this.selection[slot];
    if (revision === null || !this.sources[slot]) return;
    void this.renderSlot(slot, revision, {
      position: snapshot.position,
      playAfter: snapshot.playing,
      retry: false,
    });
  }

  cancelRender(): void {
    if (!this.renderRequest) return;
    this.abortRender();
    this.publish();
  }

  seek(seconds: number): void {
    this.player.seek(seconds);
  }

  destroy(): void {
    this.abortRender();
    this.unsubscribePlayer();
    this.mediaSession.destroy();
    this.player.destroy();
  }

  private resetProject(): void {
    this.abortRender();
    this.selection = { a: 'head', b: null };
    this.clearSources();
    if (this.player.getSnapshot().active !== 'a') this.player.selectSlot('a');
  }

  private clearSources(): void {
    this.clearSlotSource('a');
    this.clearSlotSource('b');
  }

  private clearSlotSource(slot: AuditionSlot): void {
    this.sources[slot] = null;
    this.player.setSource(slot, null);
  }

  private abortRender(): void {
    const request = this.renderRequest;
    if (!request) return;
    this.renderRequest = null;
    request.controller.abort();
    if (request.retry) this.clearSlotSource(request.slot);
  }

  private async renderSlot(
    slot: AuditionSlot,
    revision: AuditionVersion,
    options: { position: number; playAfter: boolean; retry: boolean },
  ): Promise<void> {
    this.abortRender();
    const controller = new AbortController();
    const request: RenderRequest = {
      slot,
      revision,
      position: options.position,
      retry: options.retry,
      sequence: this.host.sequence,
      controller,
      playAfter: options.playAfter,
    };
    this.renderRequest = request;
    this.publish();
    const jobId = await this.renderAuditionFile(request.revision, request.controller.signal);
    if (this.renderRequest !== request) return;
    this.renderRequest = null;
    if (jobId === null) {
      if (request.retry) this.clearSlotSource(request.slot);
      this.publish();
      return;
    }
    const source: RenderedAudition = {
      revision: request.revision,
      sequence: request.sequence,
      url: auditionAudioUrl(jobId),
      retried: request.retry,
    };
    this.sources[request.slot] = source;
    this.player.setSource(request.slot, source.url, request.position);
    this.publish();
    if (this.player.getSnapshot().active === request.slot && request.playAfter) {
      this.player.play();
    }
  }

  private handlePlayerError(error: AuditionPlayerError): void {
    if (error.kind === 'play') {
      notify.error('Playback could not start', { cause: error.cause });
      return;
    }
    const source = this.sources[error.slot];
    if (!source || source.url !== error.url) return;
    if (source.retried) {
      this.clearSlotSource(error.slot);
      this.publish();
      notify.error('Audio could not be loaded', { cause: error.cause });
      return;
    }
    this.sources[error.slot] = { ...source, retried: true };
    this.publish();
    void this.renderSlot(error.slot, source.revision, {
      position: this.player.getSnapshot().position,
      playAfter: error.resume,
      retry: true,
    });
  }

  private buildSnapshot(): AuditionDeckSnapshot {
    const player = this.player.getSnapshot();
    return {
      versionA: this.selection.a,
      versionB: this.selection.b,
      activeSlot: player.active,
      rendering: this.renderRequest !== null,
      updateAvailable: auditionNeedsUpdate(
        this.sources[player.active],
        this.selection[player.active],
        this.host.sequence,
      ),
      head: this.host.head,
      player,
    };
  }

  private publish(): void {
    const next = this.buildSnapshot();
    const source = this.sources[next.activeSlot];
    this.mediaSession.setTrack(
      source
        ? {
            title: this.host.projectName,
            version: revisionOptionLabel(source.revision, this.host.head),
          }
        : null,
    );
    if (sameSnapshot(next, this.snapshot)) return;
    this.snapshot = next;
    for (const listener of [...this.listeners]) listener();
  }
}
