import type { CompressorMode, InternalEffectType, ReverbMode, SaturatorMode } from './generated';

/** One native effect the Desktop can insert, in catalog order. */
export interface NativeEffectChoice {
  effectType: InternalEffectType;
  label: string;
}

export const NATIVE_EFFECTS: readonly NativeEffectChoice[] = [
  { effectType: { kind: 'eq' }, label: 'EQ' },
  { effectType: { kind: 'compressor', mode: 'clean' }, label: 'Compressor' },
  { effectType: { kind: 'gate' }, label: 'Gate' },
  { effectType: { kind: 'limiter' }, label: 'Limiter' },
  { effectType: { kind: 'utility' }, label: 'Utility' },
  { effectType: { kind: 'transient_shaper' }, label: 'Transient Shaper' },
  { effectType: { kind: 'filter' }, label: 'Filter' },
  { effectType: { kind: 'delay' }, label: 'Delay' },
  { effectType: { kind: 'phaser' }, label: 'Phaser' },
  { effectType: { kind: 'flanger' }, label: 'Flanger' },
  { effectType: { kind: 'tremolo' }, label: 'Tremolo' },
  { effectType: { kind: 'clipper' }, label: 'Clipper' },
  { effectType: { kind: 'saturator', mode: 'tape' }, label: 'Saturator' },
  { effectType: { kind: 'bitcrusher' }, label: 'Bitcrusher' },
  { effectType: { kind: 'reverb', mode: 'plate' }, label: 'Reverb' },
  { effectType: { kind: 'chorus' }, label: 'Chorus' },
];

/** Modes of the effect families that carry one, in catalog order. */
export const NATIVE_EFFECT_MODES = {
  compressor: ['clean', 'character'],
  saturator: ['tape', 'drive', 'wavefold'],
  reverb: ['plate', 'room', 'ambient'],
} as const satisfies {
  compressor: readonly CompressorMode[];
  saturator: readonly SaturatorMode[];
  reverb: readonly ReverbMode[];
};

export type NativeEffectMode = CompressorMode | SaturatorMode | ReverbMode;

/** Modes selectable for one effect, or `undefined` for a mode-less effect. */
export function nativeEffectModes(
  effectType: InternalEffectType,
): readonly NativeEffectMode[] | undefined {
  switch (effectType.kind) {
    case 'compressor':
      return NATIVE_EFFECT_MODES.compressor;
    case 'saturator':
      return NATIVE_EFFECT_MODES.saturator;
    case 'reverb':
      return NATIVE_EFFECT_MODES.reverb;
    default:
      return undefined;
  }
}

/** The mode of a mode-carrying effect, or `undefined` when it has none. */
export function nativeEffectMode(effectType: InternalEffectType): NativeEffectMode | undefined {
  switch (effectType.kind) {
    case 'compressor':
    case 'saturator':
    case 'reverb':
      return effectType.mode;
    default:
      return undefined;
  }
}

/** The same effect in another mode; mode-less effects are returned unchanged. */
export function nativeEffectWithMode(
  effectType: InternalEffectType,
  mode: NativeEffectMode,
): InternalEffectType {
  switch (effectType.kind) {
    case 'compressor':
      return { kind: 'compressor', mode: mode as CompressorMode };
    case 'saturator':
      return { kind: 'saturator', mode: mode as SaturatorMode };
    case 'reverb':
      return { kind: 'reverb', mode: mode as ReverbMode };
    default:
      return effectType;
  }
}
