/**
 * Runs once per playback frame. It reads the layout and returns the DOM writes
 * that follow from it, or nothing when the frame leaves the DOM as it is.
 */
export type PlaybackFrameCallback = () => (() => void) | undefined;

/** The views drawn on the frames of the playback clock. */
export class PlaybackFrames {
  private readonly subscribers = new Set<PlaybackFrameCallback>();

  subscribe(callback: PlaybackFrameCallback): () => void {
    this.subscribers.add(callback);
    return () => {
      this.subscribers.delete(callback);
    };
  }

  /** Completes the reads of every view before the first write, so no write forces a layout. */
  run(): void {
    const writes = [...this.subscribers].map(
      (callback) => [callback, this.attempt(callback)] as const,
    );
    for (const [callback, write] of writes) {
      // An earlier write may render and unmount a later view.
      if (write && this.subscribers.has(callback)) this.attempt(write);
    }
  }

  /** Reports a failure as uncaught and keeps the clock and the other views running. */
  private attempt<Result>(step: () => Result): Result | undefined {
    try {
      return step();
    } catch (error) {
      reportError(error);
      return undefined;
    }
  }
}
