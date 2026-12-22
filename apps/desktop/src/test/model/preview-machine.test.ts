import { describe, expect, it } from 'vitest';
import {
  initialPreviewState,
  previewValue,
  reducePreview,
  type PreviewEvent,
  type PreviewState,
} from '@/model/preview-machine';

const canonical = 0;

function run(events: PreviewEvent[], from: PreviewState = initialPreviewState(canonical, false)) {
  return events.reduce((state, event) => reducePreview(state, event).nextState, from);
}

/** A drag that has sent a preview to the Runtime. */
const dragging = () => run([{ type: 'begin' }, { type: 'change', value: 5 }]);

describe('preview machine', () => {
  it.each<[string, PreviewEvent, number]>([
    ['cancel', { type: 'cancel' }, canonical],
    ['disable', { type: 'disabledChanged', disabled: true }, canonical],
    ['A/B audition', { type: 'auditionChanged', active: true }, canonical],
    ['scope change', { type: 'scopeChanged', value: 9 }, 9],
    ['unmount', { type: 'unmount' }, canonical],
  ])('drops the drag and restores the preview on %s', (_, event, shown) => {
    // Arrange
    const state = dragging();

    // Act
    const { nextState, effects } = reducePreview(state, event);

    // Assert
    expect(nextState.phase.kind).toBe('idle');
    expect(previewValue(nextState)).toBe(shown);
    expect(effects).toEqual([
      { type: 'restorePreview', value: canonical, version: nextState.version },
    ]);
  });

  it.each([
    { ok: true, shown: 5, restored: false },
    { ok: false, shown: canonical, restored: true },
  ])('settles a commit with ok=$ok', ({ ok, shown, restored }) => {
    // Arrange
    const state = run([{ type: 'commit', value: 5 }], dragging());
    const { phase } = state;
    if (phase.kind !== 'committing') throw new Error('commit did not start');

    // Act
    const { nextState, effects } = reducePreview(state, {
      type: 'commitSettled',
      interactionId: phase.interactionId,
      ok,
      nextCanonical: shown,
    });

    // Assert
    expect(nextState.phase.kind).toBe('idle');
    expect(previewValue(nextState)).toBe(shown);
    expect(nextState.phase.dirty).toBe(restored);
    expect(effects).toEqual(
      restored ? [{ type: 'restorePreview', value: shown, version: nextState.version }] : [],
    );
  });

  it('clears dirty only when the latest restore completes', () => {
    // Arrange
    const first = run([{ type: 'cancel' }], dragging());
    const second = run([{ type: 'begin' }, { type: 'cancel' }], first);

    // Act
    const stale = run([{ type: 'previewRestored', version: first.version }], second);
    const latest = run([{ type: 'previewRestored', version: second.version }], second);

    // Assert
    expect(stale.phase.dirty).toBe(true);
    expect(latest.phase.dirty).toBe(false);
  });

  it('accepts a canonical update that already matches a committing draft without restoring', () => {
    // Arrange
    const committing = run([{ type: 'commit', value: 5 }], dragging());
    const { phase } = committing;
    if (phase.kind !== 'committing') throw new Error('commit did not start');

    // Act
    const { nextState, effects } = reducePreview(committing, {
      type: 'canonicalUpdated',
      value: 5,
    });

    // Assert
    expect(nextState.version).toBe(committing.version);
    expect(nextState.phase).toEqual({ ...phase, canonical: 5 });
    expect(effects).toEqual([]);
    expect(previewValue(nextState)).toBe(5);
  });

  it('restores a different canonical value received while committing', () => {
    // Arrange
    const committing = run([{ type: 'commit', value: 5 }], dragging());

    // Act
    const { nextState, effects } = reducePreview(committing, {
      type: 'canonicalUpdated',
      value: 8,
    });

    // Assert
    expect(nextState.phase).toMatchObject({ kind: 'committing', canonical: 8, draft: 8 });
    expect(effects).toEqual([{ type: 'restorePreview', value: 8, version: nextState.version }]);
  });

  it('cancels a commit in progress when the edit scope changes', () => {
    // Arrange
    const committing = run([{ type: 'commit', value: 5 }], dragging());

    // Act
    const { nextState, effects } = reducePreview(committing, {
      type: 'scopeChanged',
      value: 9,
    });

    // Assert
    expect(nextState.phase).toMatchObject({ kind: 'idle', canonical: 9, dirty: true });
    expect(previewValue(nextState)).toBe(9);
    expect(effects).toEqual([
      { type: 'restorePreview', value: canonical, version: nextState.version },
    ]);
  });

  it('ignores commitSettled for a different interaction', () => {
    // Arrange
    const committing = run([{ type: 'commit', value: 5 }], dragging());
    const { phase } = committing;
    if (phase.kind !== 'committing') throw new Error('commit did not start');

    // Act
    const { nextState, effects } = reducePreview(committing, {
      type: 'commitSettled',
      interactionId: phase.interactionId + 1,
      ok: true,
      nextCanonical: 5,
    });

    // Assert
    expect(nextState).toBe(committing);
    expect(effects).toEqual([]);
  });
});
