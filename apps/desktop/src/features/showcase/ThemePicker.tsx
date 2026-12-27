import { lazy, Suspense } from 'react';
import { errorText } from '@/shared/errors';
import { InlineMessage } from '@/shared/ui/message/InlineMessage';

/** The list comes with the renderer, which stays out of the startup bundle. */
const ThemeList = lazy(() =>
  import('./ThemeList').then(
    (module) => ({ default: module.ThemeList }),
    (error: unknown) => ({
      default: () => <InlineMessage tone="danger">{errorText(error)}</InlineMessage>,
    }),
  ),
);

/** Chooses the Showcase theme for this device; fills whatever surface it is placed on. */
export function ThemePicker({ large = false }: { large?: boolean }) {
  return (
    <Suspense fallback={null}>
      <ThemeList large={large} />
    </Suspense>
  );
}
