import type { TransportStatus } from '@/model/generated';

const PENDING_AGE_MS = 1_000;
const SEEK_FILTER_MS = 1_000;

interface PendingStatus {
  readonly status: TransportStatus;
  readonly receivedAt: number;
}

interface SeekBarrier {
  readonly maxSequence: number;
  readonly clockGeneration: number | null;
  timer: ReturnType<typeof setTimeout> | null;
}

interface HeardClock {
  generation: number;
  sample: number;
}

function low32(value: number): number {
  return value >>> 0;
}

/** Releases transport statuses only once the sound they describe has been heard. */
export class HeardTransport {
  private listening = false;
  private buffered = false;
  private pending: PendingStatus[] = [];
  private lastReceived: TransportStatus | null = null;
  private seekBarrier: SeekBarrier | null = null;
  private ageTimer: ReturnType<typeof setTimeout> | null = null;
  private latestHeard: HeardClock | null = null;

  private readonly deliver: (status: TransportStatus) => void;

  constructor(deliver: (status: TransportStatus) => void) {
    this.deliver = deliver;
  }

  setListening(listening: boolean): void {
    if (this.listening === listening) return;
    this.listening = listening;
    if (!listening) this.flushPending();
  }

  setBuffered(buffered: boolean): void {
    if (this.buffered === buffered) return;
    this.buffered = buffered;
    if (!buffered && this.latestPendingState() !== 'playing') this.flushPending();
  }

  accept(status: TransportStatus): void {
    if (
      !this.lastReceived ||
      this.lastReceived.clockGeneration !== status.clockGeneration ||
      status.appliedCommandSequence >= this.lastReceived.appliedCommandSequence
    ) {
      this.lastReceived = status;
    }
    const barrier = this.seekBarrier;
    if (barrier) {
      if (this.isBeforeSeek(status, barrier)) return;
      this.clearSeekBarrier();
    }

    if (!this.listening || (!this.buffered && status.state !== 'playing')) {
      this.pending = [];
      this.clearAgeTimer();
      this.deliver(status);
      return;
    }

    this.pending.push({ status, receivedAt: Date.now() });
    this.rescheduleAgeTimer();
    if (
      this.latestHeard &&
      low32(status.clockGeneration) === this.latestHeard.generation &&
      status.audioClockSample <= this.latestHeard.sample
    ) {
      this.releaseUpTo(this.latestHeard.generation, this.latestHeard.sample);
    }
  }

  noteSeekCommand(): void {
    const last = this.lastReceived;
    const barrier: SeekBarrier = {
      maxSequence: last ? last.appliedCommandSequence : 0,
      clockGeneration: last ? last.clockGeneration : null,
      timer: null,
    };
    const previousTimer = this.seekBarrier?.timer;
    if (previousTimer !== null && previousTimer !== undefined) clearTimeout(previousTimer);
    barrier.timer = setTimeout(() => {
      if (this.seekBarrier === barrier) this.seekBarrier = null;
    }, SEEK_FILTER_MS);
    this.seekBarrier = barrier;
    this.pending = this.pending.filter(({ status }) => !this.isBeforeSeek(status, barrier));
    this.rescheduleAgeTimer();
  }

  heard(clockGeneration: number, audioClockSample: number, outputLatencySeconds: number): void {
    const generation = low32(clockGeneration);
    const latencyMs =
      Number.isFinite(outputLatencySeconds) && outputLatencySeconds > 0
        ? outputLatencySeconds * 1000
        : 0;
    if (latencyMs <= 0) {
      this.releaseUpTo(generation, audioClockSample);
      return;
    }
    setTimeout(() => this.releaseUpTo(generation, audioClockSample), latencyMs);
  }

  private latestPendingState(): TransportStatus['state'] | null {
    const latest = this.pending[this.pending.length - 1];
    return latest ? latest.status.state : null;
  }

  private isBeforeSeek(status: TransportStatus, barrier: SeekBarrier): boolean {
    if (barrier.clockGeneration !== null && status.clockGeneration !== barrier.clockGeneration) {
      return false;
    }
    return status.appliedCommandSequence <= barrier.maxSequence;
  }

  private clearSeekBarrier(): void {
    const timer = this.seekBarrier?.timer;
    if (timer !== null && timer !== undefined) clearTimeout(timer);
    this.seekBarrier = null;
  }

  private releaseUpTo(generation: number, sample: number): void {
    if (!this.latestHeard || this.latestHeard.generation !== generation) {
      this.latestHeard = { generation, sample };
    } else if (sample > this.latestHeard.sample) {
      this.latestHeard.sample = sample;
    }
    const heard = this.latestHeard;
    const index = this.pending.findLastIndex(
      ({ status }) =>
        low32(status.clockGeneration) === heard.generation &&
        status.audioClockSample <= heard.sample,
    );
    const newest = this.pending[index];
    if (!newest) return;
    this.pending.splice(0, index + 1);
    this.rescheduleAgeTimer();
    this.deliver(newest.status);
  }

  private flushPending(): void {
    this.clearAgeTimer();
    const latest = this.pending[this.pending.length - 1];
    this.pending = [];
    if (latest) this.deliver(latest.status);
  }

  private clearAgeTimer(): void {
    if (this.ageTimer === null) return;
    clearTimeout(this.ageTimer);
    this.ageTimer = null;
  }

  private rescheduleAgeTimer(): void {
    this.clearAgeTimer();
    const oldest = this.pending[0];
    if (!oldest) return;
    const remaining = Math.max(0, PENDING_AGE_MS - (Date.now() - oldest.receivedAt));
    this.ageTimer = setTimeout(() => {
      this.ageTimer = null;
      this.deliverExpired();
    }, remaining);
  }

  private deliverExpired(): void {
    const oldest = this.pending[0];
    if (!oldest) return;
    if (Date.now() - oldest.receivedAt >= PENDING_AGE_MS) {
      this.flushPending();
      return;
    }
    this.rescheduleAgeTimer();
  }
}
