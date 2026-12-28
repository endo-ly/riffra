import type {
  AudioStatus,
  AuditionStatus,
  BackgroundJobStatus,
  BootstrapState,
  BrowserAccessState,
  ClientCanonicalState,
  HostConnectionState,
  ProjectActivationResult,
  ProjectState,
  RigState,
  RuntimeProjectionStatus,
  ScoreSyncStatus,
  TransportStatus,
} from '@/model/generated';
import type { SessionReadModel } from '@/model/session-read-model';

/** One Host connection; a new Host replaces it. */
export interface HostScope {
  readonly hostGeneration: number;
}

/** One Project session on one Host; opening another Project replaces it. */
export interface ProjectScope {
  readonly generation: number;
  readonly hostGeneration: number;
  readonly projectId: string | null;
  readonly sessionId: string | null;
}

type BootstrapStatus =
  | { readonly kind: 'idle' }
  | { readonly kind: 'loading' }
  | { readonly kind: 'ready'; readonly boot: BootstrapState }
  | { readonly kind: 'error'; readonly message: string };

interface AppUpdateStatus {
  readonly availableVersion: string | null;
  /** "Later" hides the offer until the next manual check or launch. */
  readonly postponed: boolean;
  /** Riffra is installing the update and restarts once it is applied. */
  readonly installing: boolean;
}

/** State owned by the Host, together with the commands in flight against it. */
export interface HostMirrorState {
  readonly hostScope: HostScope;
  readonly projectScope: ProjectScope;
  readonly hostConnection: HostConnectionState;
  readonly hostReconnecting: boolean;
  readonly hostError: string | null;
  readonly bootstrap: BootstrapStatus;
  readonly lastActivation: { readonly projectId: string; readonly sequence: number } | null;
  readonly projectSwitching: boolean;
  readonly projectError: string | null;
  readonly scoreSync: ScoreSyncStatus | null;
  /** The revision the Host plays instead of the head, or none. */
  readonly audition: AuditionStatus;
  readonly historyRestoring: boolean;
  readonly runtimeStarted: boolean;
  readonly runtimeStartupFinished: boolean;
  readonly runtimeProjection: RuntimeProjectionStatus;
  readonly runtimeProjectionFailure: string | null;
  readonly projectionRetrying: boolean;
  readonly audioStatus: AudioStatus;
  readonly recordingCommandPending: boolean;
  readonly recordingStopPending: boolean;
  readonly transportStatus: TransportStatus | null;
  readonly transportDisplayTick: number;
  readonly rigState: RigState;
  readonly jobsById: Readonly<Partial<Record<string, BackgroundJobStatus>>>;
  /** The job the progress indicator follows. */
  readonly foregroundJobId: string | null;
  readonly browserAccess: BrowserAccessState;
  readonly appUpdate: AppUpdateStatus;
  readonly readModel: SessionReadModel | null;
}

export type HostMirrorEvent =
  | {
      readonly type: 'hostConnectionChanged';
      readonly state: HostConnectionState;
      readonly bootstrap: BootstrapState | null;
      readonly error: string | null;
    }
  | { readonly type: 'hostReconnectingChanged'; readonly reconnecting: boolean }
  | { readonly type: 'hostErrorChanged'; readonly error: string | null }
  | { readonly type: 'bootstrapStarted' }
  | { readonly type: 'bootstrapped'; readonly boot: BootstrapState }
  | { readonly type: 'bootstrapFailed'; readonly message: string }
  | { readonly type: 'canonicalChanged'; readonly canonical: ClientCanonicalState }
  | { readonly type: 'projectActivated'; readonly activation: ProjectActivationResult }
  | { readonly type: 'projectListChanged'; readonly projectState: ProjectState }
  | { readonly type: 'projectSwitchingChanged'; readonly switching: boolean }
  | { readonly type: 'projectErrorChanged'; readonly error: string | null }
  | { readonly type: 'scoreSyncChanged'; readonly status: ScoreSyncStatus }
  | { readonly type: 'auditionChanged'; readonly status: AuditionStatus }
  | { readonly type: 'historyRestoringChanged'; readonly restoring: boolean }
  | { readonly type: 'runtimeStartupFinished'; readonly succeeded: boolean }
  | { readonly type: 'runtimeProjectionChanged'; readonly status: RuntimeProjectionStatus }
  | { readonly type: 'projectionRetryStarted' }
  | { readonly type: 'projectionRetryFailed' }
  | { readonly type: 'projectionRetryFinished' }
  | { readonly type: 'audioStatusChanged'; readonly status: AudioStatus }
  | { readonly type: 'recordingCommandPendingChanged'; readonly pending: boolean }
  | { readonly type: 'recordingStopAccepted'; readonly status: AudioStatus }
  | { readonly type: 'transportStatusChanged'; readonly status: TransportStatus | null }
  | { readonly type: 'transportTickDisplayed'; readonly tick: number }
  | { readonly type: 'rigStateChanged'; readonly state: RigState }
  | { readonly type: 'jobStatusChanged'; readonly status: BackgroundJobStatus }
  | { readonly type: 'foregroundJobChanged'; readonly jobId: string | null }
  | { readonly type: 'browserAccessChanged'; readonly state: BrowserAccessState }
  | { readonly type: 'appUpdateChanged'; readonly patch: Partial<AppUpdateStatus> };
