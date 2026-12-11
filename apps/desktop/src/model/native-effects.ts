import type { InternalEffectType } from './generated';

/** One native effect the Desktop can insert, in catalog order. */
export interface NativeEffectChoice {
  effectType: InternalEffectType;
  label: string;
}

export const NATIVE_EFFECTS: readonly NativeEffectChoice[] = [
  { effectType: { kind: 'eq' }, label: 'EQ' },
  { effectType: { kind: 'compressor', mode: 'clean' }, label: 'Compressor' },
  { effectType: { kind: 'utility' }, label: 'Utility' },
];
