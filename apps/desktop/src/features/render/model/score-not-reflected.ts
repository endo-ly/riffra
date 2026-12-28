import type { ScoreDiagnostic } from '@/model/generated';
import { NativeCommandError } from '@/native/invoke';

/**
 * Returns why the linked Score could not be reflected when that kept a render
 * from starting, or `null` for any other failure.
 */
export function scoreNotReflected(error: unknown): ScoreDiagnostic[] | null {
  if (!(error instanceof NativeCommandError)) return null;
  const { details } = error;
  if (
    typeof details !== 'object' ||
    details === null ||
    !('reason' in details) ||
    details.reason !== 'scoreNotReflected' ||
    !('diagnostics' in details) ||
    !Array.isArray(details.diagnostics)
  )
    return null;
  return details.diagnostics as ScoreDiagnostic[];
}
