import type { ShowcaseFrame } from '@/session';

/** The frames Showcase can be shown in, in the order the pickers show them. */
export const SHOWCASE_FRAMES: readonly { readonly value: ShowcaseFrame; readonly label: string }[] =
  [
    { value: 'free', label: 'Fit' },
    { value: '16:9', label: '16:9' },
    { value: '9:16', label: '9:16' },
  ];
