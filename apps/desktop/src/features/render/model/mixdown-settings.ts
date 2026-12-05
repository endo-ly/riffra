import type { MixdownSettings, RenderConditions } from '@/model/generated';

/** The mixdown fields the dialog edits: the song's master envelope and the render's tail. */
export type MixdownForm = MixdownSettings & Pick<RenderConditions, 'tailSeconds'>;

export function sameMixdownForm(left: MixdownForm, right: MixdownForm) {
  const sameMastering =
    left.mastering === null || right.mastering === null
      ? left.mastering === right.mastering
      : left.mastering.integratedLufs === right.mastering.integratedLufs &&
        left.mastering.truePeakDb === right.mastering.truePeakDb &&
        left.mastering.loudnessRangeLu === right.mastering.loudnessRangeLu;
  return (
    left.musicalEndTick === right.musicalEndTick &&
    left.tailSeconds === right.tailSeconds &&
    left.fadeOutSeconds === right.fadeOutSeconds &&
    sameMastering
  );
}
