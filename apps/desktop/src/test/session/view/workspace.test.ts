// @vitest-environment jsdom
import { describe, expect, it } from 'vitest';
import type { MidiClip } from '@/model/generated';
import { asClipId, asTrackId } from '@/model/ids';
import { createSessionStore } from '@/session/store';
import { createWorkspaceActions } from '@/session/view/actions';
import { createFakeNativeApi } from '@/test/support/fake-native-api';

const clip: MidiClip = {
  instrumentControlEvents: [],
  id: asClipId('clip:lower-area'),
  name: 'Lower Area Clip',
  trackId: asTrackId('track:instrument'),
  startTick: 0,
  durationTicks: 960,
  notes: [],
  events: [],
  muted: false,
  loopEnabled: false,
};

describe('workspace', () => {
  it('switches between the Mixer and MIDI editor while keeping resize state coherent', () => {
    const api = createFakeNativeApi();
    const store = createSessionStore();
    const workspace = createWorkspaceActions(store.updateView);
    const lower = () => store.getState().view.workspace.lower;
    const session = {
      ...api.bootstrapState.canonical.session,
      arrangement: { ...api.bootstrapState.canonical.session.arrangement, midiClips: [clip] },
    };
    store.dispatchHostEvent({
      type: 'bootstrapped',
      boot: { ...api.bootstrapState, canonical: { ...api.bootstrapState.canonical, session } },
    });
    workspace.openMidiEditor(clip.id);
    expect(lower().view).toBe('midiEditor');
    expect(lower().activeMidiClipId).toBe(clip.id);
    expect(store.getState().view.workspace.selection).toEqual({
      kind: 'clips',
      clipIds: [clip.id],
    });
    workspace.setLowerCollapsed(true);
    expect(lower().collapsed).toBe(true);
    expect(lower().maximized).toBe(false);
    workspace.setLowerMaximized(true);
    expect(lower().maximized).toBe(true);
    expect(lower().collapsed).toBe(false);
    workspace.toggleLowerView('mixer');
    expect(lower().view).toBe('mixer');
    workspace.toggleLowerView('midiEditor');
    expect(lower().view).toBe('midiEditor');
    expect(lower().maximized).toBe(true);
    workspace.closeLower();
    workspace.toggleLowerView('mixer');
    expect(lower().view).toBe('mixer');
    workspace.toggleLowerView('mixer');
    expect(lower().view).toBe('closed');
    store.dispatchHostEvent({
      type: 'canonicalChanged',
      canonical: {
        ...api.bootstrapState.canonical,
        sequence: api.bootstrapState.canonical.sequence + 1,
        session: { ...session, arrangement: { ...session.arrangement, midiClips: [] } },
      },
    });
    expect(store.getState().view.workspace.selection).toEqual({ kind: 'none' });
    expect(lower().activeMidiClipId).toBeNull();
    expect(lower().view).toBe('closed');
  });

  it('keeps the presentation mode across Project changes', () => {
    // Arrange
    const api = createFakeNativeApi();
    const store = createSessionStore();
    const workspace = createWorkspaceActions(store.updateView);
    store.dispatchHostEvent({ type: 'bootstrapped', boot: api.bootstrapState });
    workspace.setViewMode('showcase');
    workspace.setShowcaseColorMode('velocity');
    const boot = structuredClone(api.bootstrapState);

    // Act
    store.dispatchHostEvent({
      type: 'projectActivated',
      activation: {
        canonical: {
          ...boot.canonical,
          projectId: 'other-project',
          sequence: boot.canonical.sequence + 1,
        },
        projectState: { ...boot.projectState, activeProjectId: 'other-project' },
        recovered: boot.recovered,
      },
    });

    // Assert
    expect(store.getState().view.workspace.viewMode).toBe('showcase');
    expect(store.getState().view.workspace.showcaseColorMode).toBe('velocity');
  });
});
