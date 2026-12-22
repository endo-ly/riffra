/**
 * Lifecycle of one edited value: a Runtime-only preview while editing, then one
 * commit. Pure; the caller runs the returned effects.
 */
type PreviewPhase =
  | { readonly kind: 'idle'; readonly canonical: number; readonly dirty: boolean }
  | {
      readonly kind: 'dragging';
      readonly canonical: number;
      readonly draft: number;
      readonly dirty: boolean;
      readonly interactionId: number;
    }
  | {
      readonly kind: 'committing';
      readonly canonical: number;
      readonly draft: number;
      readonly dirty: boolean;
      readonly interactionId: number;
    };

export interface PreviewState {
  readonly phase: PreviewPhase;
  /** Issues interaction ids and preview versions; only the latest preview request is sent. */
  readonly version: number;
  /** The last edit was committed or canceled, so further commits of it are ignored. */
  readonly settled: boolean;
  readonly disabled: boolean;
}

export type PreviewEvent =
  | { readonly type: 'begin' }
  | { readonly type: 'change'; readonly value: number }
  | { readonly type: 'commit'; readonly value: number }
  | { readonly type: 'cancel' }
  | { readonly type: 'canonicalUpdated'; readonly value: number }
  | { readonly type: 'scopeChanged'; readonly value: number }
  | { readonly type: 'auditionChanged'; readonly active: boolean }
  | { readonly type: 'disabledChanged'; readonly disabled: boolean }
  | { readonly type: 'previewRestored'; readonly version: number }
  | {
      readonly type: 'commitSettled';
      readonly interactionId: number;
      readonly ok: boolean;
      readonly nextCanonical: number;
    }
  | { readonly type: 'unmount' };

export type PreviewEffect =
  /** Sends the preview after a debounce, unless a newer request replaced it. */
  | { readonly type: 'schedulePreview'; readonly value: number; readonly version: number }
  /** Sends the preview at once, ahead of the commit. */
  | { readonly type: 'flushPreview'; readonly value: number; readonly version: number }
  /** Returns the Runtime to the committed value. */
  | { readonly type: 'restorePreview'; readonly value: number; readonly version: number }
  | { readonly type: 'submitCommit'; readonly value: number; readonly interactionId: number };

interface PreviewTransition {
  readonly nextState: PreviewState;
  readonly effects: readonly PreviewEffect[];
}

export function initialPreviewState(canonical: number, disabled: boolean): PreviewState {
  return {
    phase: { kind: 'idle', canonical, dirty: false },
    version: 0,
    settled: false,
    disabled,
  };
}

/** The value to show: the edited value while editing, otherwise the committed one. */
export function previewValue({ phase }: PreviewState): number {
  return phase.kind === 'idle' ? phase.canonical : phase.draft;
}

/** A transition without effects. */
const quiet = (nextState: PreviewState): PreviewTransition => ({ nextState, effects: [] });

/** Ends any edit and returns the Runtime to the committed value if a preview left it elsewhere. */
function abandon(state: PreviewState, canonical: number, settled: boolean): PreviewTransition {
  const version = state.version + 1;
  const { dirty } = state.phase;
  return {
    nextState: { ...state, phase: { kind: 'idle', canonical, dirty }, version, settled },
    effects: dirty ? [{ type: 'restorePreview', value: canonical, version }] : [],
  };
}

export function reducePreview(state: PreviewState, event: PreviewEvent): PreviewTransition {
  const { phase } = state;
  switch (event.type) {
    case 'begin': {
      const version = state.version + 1;
      return {
        nextState: {
          ...state,
          version,
          settled: false,
          phase: {
            kind: 'dragging',
            canonical: phase.canonical,
            draft: previewValue(state),
            dirty: phase.dirty,
            interactionId: version,
          },
        },
        effects: [],
      };
    }
    case 'change': {
      const version = state.version + 1;
      const preview = !state.disabled && Number.isFinite(event.value);
      return {
        nextState: {
          ...state,
          version,
          settled: false,
          phase: {
            kind: 'dragging',
            canonical: phase.canonical,
            draft: event.value,
            dirty: phase.dirty || preview,
            interactionId: phase.kind === 'dragging' ? phase.interactionId : version,
          },
        },
        effects: preview ? [{ type: 'schedulePreview', value: event.value, version }] : [],
      };
    }
    case 'commit': {
      if (phase.kind === 'committing' || (phase.kind === 'idle' && state.settled))
        return quiet(state);
      if (state.disabled || !Number.isFinite(event.value))
        return abandon(state, phase.canonical, false);
      const version = state.version + 1;
      const interactionId = phase.kind === 'dragging' ? phase.interactionId : version;
      return {
        nextState: {
          ...state,
          version,
          phase: {
            kind: 'committing',
            canonical: phase.canonical,
            draft: event.value,
            dirty: true,
            interactionId,
          },
        },
        effects: [
          { type: 'flushPreview', value: event.value, version },
          { type: 'submitCommit', value: event.value, interactionId },
        ],
      };
    }
    case 'cancel':
      return abandon(state, phase.canonical, true);
    case 'canonicalUpdated': {
      if (event.value === phase.canonical) return quiet(state);
      if (phase.kind === 'dragging')
        return quiet({ ...state, phase: { ...phase, canonical: event.value } });
      if (phase.kind === 'committing' && event.value === phase.draft)
        return quiet({ ...state, phase: { ...phase, canonical: event.value } });
      const version = state.version + 1;
      return {
        nextState: {
          ...state,
          version,
          phase:
            phase.kind === 'idle'
              ? { ...phase, canonical: event.value }
              : { ...phase, canonical: event.value, draft: event.value },
        },
        effects: phase.dirty ? [{ type: 'restorePreview', value: event.value, version }] : [],
      };
    }
    case 'scopeChanged': {
      const restored = abandon(state, phase.canonical, false);
      return {
        nextState: {
          ...restored.nextState,
          phase: { ...restored.nextState.phase, canonical: event.value },
        },
        effects: restored.effects,
      };
    }
    case 'auditionChanged':
      return event.active && (phase.kind === 'dragging' || (phase.kind === 'idle' && phase.dirty))
        ? abandon(state, phase.canonical, true)
        : quiet(state);
    case 'disabledChanged': {
      const next = { ...state, disabled: event.disabled };
      if (!event.disabled || !phase.dirty) return quiet(next);
      if (phase.kind !== 'committing') return abandon(next, phase.canonical, state.settled);
      const version = state.version + 1;
      return {
        nextState: { ...next, version, phase: { ...phase, draft: phase.canonical } },
        effects: [{ type: 'restorePreview', value: phase.canonical, version }],
      };
    }
    case 'previewRestored':
      return event.version === state.version
        ? quiet({ ...state, phase: { ...phase, dirty: false } })
        : quiet(state);
    case 'commitSettled': {
      if (phase.kind !== 'committing' || phase.interactionId !== event.interactionId)
        return quiet(state);
      const settled: PreviewState = {
        ...state,
        settled: true,
        phase: { kind: 'idle', canonical: event.nextCanonical, dirty: !event.ok && phase.dirty },
      };
      return event.ok ? quiet(settled) : abandon(settled, event.nextCanonical, true);
    }
    case 'unmount':
      return abandon(state, phase.canonical, state.settled);
  }
}
