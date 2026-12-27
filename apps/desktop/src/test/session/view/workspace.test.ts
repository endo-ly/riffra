// @vitest-environment jsdom
import { afterEach, describe, expect, it } from 'vitest';
import type { CreativeSession, MidiClip, MixBus, Track } from '@/model/generated';
import { asClipId, asTrackId } from '@/model/ids';
import { createSessionStore } from '@/session/store';
import { createWorkspaceActions } from '@/session/view/actions';
import { initialViewState } from '@/session/view/types';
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

const track: Track = {
  id: clip.trackId,
  name: 'Instrument',
  kind: 'instrument',
  gainDb: 0,
  pan: 0,
  effects: [],
  panLaw: 'equalPower',
  externalAudioSourceTrackIds: [],
};

const bus: MixBus = {
  id: 'bus:group',
  name: 'Group',
  kind: 'group',
  gainDb: 0,
  pan: 0,
  panLaw: 'equalPower',
  effects: [],
};

afterEach(() => localStorage.clear());

describe('workspace', () => {
  it('switches between the Mixer and MIDI editor while keeping resize state coherent', () => {
    const api = createFakeNativeApi();
    const store = createSessionStore();
    const workspace = createWorkspaceActions(store.updateView, null);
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

  it('drops a deleted Track or Bus from the selection and closes its devices', () => {
    // Arrange
    const api = createFakeNativeApi();
    const store = createSessionStore();
    const workspace = createWorkspaceActions(store.updateView, null);
    const { canonical } = api.bootstrapState;
    const { arrangement } = canonical.session;
    const accept = (step: number, tracks: Track[], buses: MixBus[]) =>
      store.dispatchHostEvent({
        type: 'canonicalChanged',
        canonical: {
          ...canonical,
          sequence: canonical.sequence + step,
          session: {
            ...canonical.session,
            arrangement: { ...arrangement, tracks, mixer: { ...arrangement.mixer, buses } },
          },
        },
      });
    const view = () => store.getState().view.workspace;
    store.dispatchHostEvent({ type: 'bootstrapped', boot: api.bootstrapState });
    accept(1, [track], [bus]);
    workspace.setSelection({ kind: 'track', trackId: track.id });
    workspace.openDevices();

    // Act
    accept(2, [], [bus]);

    // Assert
    expect(view().selection).toEqual({ kind: 'none' });
    expect(view().focusedTrackId).toBeNull();
    expect(view().lower.view).toBe('closed');

    // Act
    workspace.setSelection({ kind: 'bus', busId: bus.id });
    workspace.openDevices();
    accept(3, [], []);

    // Assert
    expect(view().selection).toEqual({ kind: 'none' });
    expect(view().lower.view).toBe('closed');
  });

  it('resets Project editing state but keeps presentation preferences across Projects', () => {
    // Arrange
    const api = createFakeNativeApi();
    const store = createSessionStore();
    const workspace = createWorkspaceActions(store.updateView, null);
    store.dispatchHostEvent({ type: 'bootstrapped', boot: api.bootstrapState });
    workspace.focusTrack(track.id);
    workspace.openMidiEditor(clip.id);
    store.updateView((view) => ({
      ...view,
      historyUi: { ...view.historyUi, selectedRowId: 'row', hasUnreadRevisions: true },
    }));
    workspace.setViewMode('showcase');
    workspace.setShowcaseColorMode('velocity');
    workspace.setShowcaseFrame('9:16');
    workspace.setShowcaseThemeId('theme-a');
    workspace.setShowcaseClean(true);
    expect(localStorage.getItem('riffra.showcaseTheme')).toBe('theme-a');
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
    expect(store.getState().view).toEqual({
      workspace: {
        ...initialViewState().workspace,
        viewMode: 'showcase',
        showcaseColorMode: 'velocity',
        showcaseFrame: '9:16',
        showcaseThemeId: 'theme-a',
        showcaseClean: true,
      },
      historyUi: initialViewState().historyUi,
    });
  });

  it('drops automation targets and change highlights when their subject disappears', () => {
    // Arrange
    const api = createFakeNativeApi();
    const store = createSessionStore();
    const workspace = createWorkspaceActions(store.updateView, null);
    const base = structuredClone(api.bootstrapState.canonical.session);
    base.arrangement.tracks = [{ ...track }];
    base.arrangement.midiClips = [{ ...clip }];
    base.arrangement.mixer.buses = [{ ...bus }];
    store.dispatchHostEvent({
      type: 'bootstrapped',
      boot: {
        ...api.bootstrapState,
        canonical: { ...api.bootstrapState.canonical, session: base },
      },
    });
    workspace.openAutomation({ kind: 'trackMix', trackId: track.id, parameter: 'volume' });
    workspace.toggleTrackAutomation(track.id);
    expect(Object.keys(store.getState().view.workspace.automation.trackTargets)).toEqual([]);
    workspace.toggleTrackAutomation(track.id);
    workspace.openAutomation({ kind: 'busMix', busId: bus.id, parameter: 'gain' });
    workspace.openMidiEditor(clip.id);
    store.updateView((view) => ({
      ...view,
      historyUi: { ...view.historyUi, selectedRowId: 'rev:2', selectedGroupIndex: 2 },
    }));
    expect(store.getState().view.workspace.automation.trackTargets[track.id]).toBeDefined();
    expect(store.getState().view.workspace.automation.mixerTarget?.kind).toBe('busMix');

    // Act
    const emptied: CreativeSession = {
      ...base,
      arrangement: {
        ...base.arrangement,
        tracks: [],
        midiClips: [],
        mixer: { ...base.arrangement.mixer, buses: [] },
      },
    };
    store.dispatchHostEvent({
      type: 'canonicalChanged',
      canonical: api.mutationResult(emptied).canonical,
    });

    // Assert
    const view = store.getState().view;
    expect(view.workspace.automation).toEqual({ trackTargets: {}, mixerTarget: null });
    expect(view.workspace.lower.view).toBe('closed');
    expect(view.historyUi.selectedGroupIndex).toBeNull();
  });
});
