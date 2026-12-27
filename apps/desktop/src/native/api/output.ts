import type { HostOutput } from '@/native/output/host-output';

export interface OutputApi {
  /** Sound from the Host played on this device, or `null` when the shell uses local outputs. */
  readonly output: HostOutput | null;
}
