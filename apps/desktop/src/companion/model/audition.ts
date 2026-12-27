export type AuditionVersion = 'head' | number;

export interface RenderedAudition {
  readonly revision: AuditionVersion;
  readonly sequence: number;
  readonly url: string;
  readonly retried: boolean;
}

/** Whether the current version's file was rendered before the canonical state last changed. */
export function auditionNeedsUpdate(
  source: RenderedAudition | null,
  selection: AuditionVersion | null,
  sequence: number,
): boolean {
  return (
    source !== null &&
    selection === 'head' &&
    source.revision === 'head' &&
    source.sequence !== sequence
  );
}
