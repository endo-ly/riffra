import { describe, expect, it } from 'vitest';
import type {
  BackgroundJobStatus,
  BootstrapState,
  CreativeSession,
  HostConnectionState,
  MidiClip,
  ScoreSyncStatus,
  Track,
} from '@/model/generated';
import { asClipId, asTrackId } from '@/model/ids';
import { disconnectedMirrorState } from '@/session/mirror/initial';
import { canonicalAcceptance, reduceHostMirror } from '@/session/mirror/reducer';
import { selectBoot, selectCanonical, selectSession } from '@/session/mirror/selectors';
import type { HostMirrorState } from '@/session/mirror/types';
import { createSessionStore } from '@/session/store';
import { createWorkspaceActions } from '@/session/view/actions';
import { createFakeNativeApi } from '@/test/support/fake-native-api';

describe('host mirror', () => {
  function bootstrapped(boot: BootstrapState) {
    return reduceHostMirror(disconnectedMirrorState(), { type: 'bootstrapped', boot });
  }

  const connection = (generation: number): HostConnectionState => ({
    mode: 'attached',
    generation,
    dataRoot: null,
    instanceId: null,
    pid: null,
    reason: null,
  });

  const connect = (state: HostMirrorState, generation: number, bootstrap: BootstrapState | null) =>
    reduceHostMirror(state, {
      type: 'hostConnectionChanged',
      state: connection(generation),
      bootstrap,
      error: null,
    });

  it('becomes ready within the connection event that carries the bootstrap', () => {
    // Arrange
    const boot = createFakeNativeApi().bootstrapState;

    // Act
    const state = connect(disconnectedMirrorState(), 1, boot);

    // Assert
    expect(state.bootstrap.kind).toBe('ready');
    expect(selectCanonical(state)).toEqual(boot.canonical);
    expect(state.projectScope.projectId).toBe(boot.projectState.activeProjectId);
  });

  it('ignores what an older Host connection delivers after a newer one', () => {
    // Arrange
    const boot = createFakeNativeApi().bootstrapState;
    const replaced = connect(connect(disconnectedMirrorState(), 1, boot), 2, null);
    const canonical = { ...boot.canonical, sequence: boot.canonical.sequence + 1 };
    const { projectState, recovered } = boot;

    // Act / Assert
    expect(connect(replaced, 1, boot)).toBe(replaced);
    expect(reduceHostMirror(replaced, { type: 'canonicalChanged', canonical })).toBe(replaced);
    expect(
      reduceHostMirror(replaced, {
        type: 'projectActivated',
        activation: { canonical, projectState, recovered },
      }),
    ).toBe(replaced);
    expect(
      reduceHostMirror(replaced, {
        type: 'scoreSyncChanged',
        status: { state: 'unlinked', projectId: boot.projectState.activeProjectId },
      }),
    ).toBe(replaced);
  });

  it('rejects delayed events of the previous Project after another one is activated', () => {
    // Arrange
    const boot = createFakeNativeApi().bootstrapState;
    const projectA = boot.projectState.activeProjectId;
    const at = (projectId: string, sequence: number) => ({
      ...boot.canonical,
      projectId,
      sequence,
    });
    const activate = (from: HostMirrorState, projectId: string, sequence: number) =>
      reduceHostMirror(from, {
        type: 'projectActivated',
        activation: {
          canonical: at(projectId, sequence),
          projectState: { ...boot.projectState, activeProjectId: projectId },
          recovered: boot.recovered,
        },
      });
    let state = activate(bootstrapped({ ...boot, canonical: at(projectA, 49) }), projectA, 50);
    state = reduceHostMirror(state, {
      type: 'scoreSyncChanged',
      status: { state: 'synced', projectId: projectA, path: 'score.yaml', sequence: 50 },
    });
    state = reduceHostMirror(state, {
      type: 'auditionChanged',
      status: { state: 'live', revision: 1 },
    });
    const scopeOfA = state.projectScope;

    // Act
    const active = activate(state, 'project:b', 51);

    // Assert
    expect(active.projectScope.generation).toBe(scopeOfA.generation + 1);
    expect(active.scoreSync).toBeNull();
    expect(active.audition).toEqual({ state: 'idle' });
    expect(activate(active, projectA, 49)).toBe(active);
    expect(
      reduceHostMirror(active, { type: 'canonicalChanged', canonical: at(projectA, 49) }),
    ).toBe(active);
    expect(
      reduceHostMirror(active, {
        type: 'scoreSyncChanged',
        status: { state: 'failed', projectId: projectA, diagnostics: [] },
      }),
    ).toBe(active);
  });

  it('rejects a projection status of an older operation', () => {
    // Arrange
    const initial = disconnectedMirrorState();
    const newer = reduceHostMirror(initial, {
      type: 'runtimeProjectionChanged',
      status: { ...initial.runtimeProjection, state: 'preparing', operationId: 3 },
    });

    // Act
    const delayed = reduceHostMirror(newer, {
      type: 'runtimeProjectionChanged',
      status: { ...initial.runtimeProjection, state: 'failed', operationId: 2 },
    });

    // Assert
    expect(delayed).toBe(newer);
  });

  it('keeps concurrent jobs apart without moving the foreground job', () => {
    // Arrange
    const jobs: BackgroundJobStatus[] = [
      { kind: 'render', id: 'render', state: 'running', progress: 0.5, message: '', result: null },
      {
        kind: 'audition',
        id: 'audition',
        state: 'running',
        progress: null,
        message: '',
        result: null,
      },
      {
        kind: 'analysisMeasure',
        id: 'measure',
        state: 'running',
        progress: null,
        message: '',
        result: null,
      },
      {
        kind: 'audition',
        id: 'audition',
        state: 'completed',
        progress: 1,
        message: '',
        result: 'audition.wav',
      },
    ];
    const tracked = reduceHostMirror(disconnectedMirrorState(), {
      type: 'foregroundJobChanged',
      jobId: 'render',
    });

    // Act
    const state = jobs.reduce(
      (current, status) => reduceHostMirror(current, { type: 'jobStatusChanged', status }),
      tracked,
    );

    // Assert
    expect(state.jobsById).toEqual({ render: jobs[0], measure: jobs[2], audition: jobs[3] });
    expect(state.foregroundJobId).toBe('render');
  });

  it('rejects terminal job rollbacks and keeps auditions out of the foreground', () => {
    // Arrange: a terminal job and a completed audition
    const audition: BackgroundJobStatus = {
      kind: 'audition',
      id: 'audition:1',
      state: 'running',
      progress: null,
      message: '',
      result: null,
    };
    const completedAudition: BackgroundJobStatus = {
      ...audition,
      state: 'completed',
      progress: 1,
      result: 'take.wav',
    };
    const completedRender: BackgroundJobStatus = {
      kind: 'render',
      id: 'render:1',
      state: 'completed',
      progress: 1,
      message: 'done',
      result: null,
    };
    const runningRender: BackgroundJobStatus = {
      kind: 'render',
      id: 'render:1',
      state: 'running',
      progress: 0.5,
      message: '',
      result: null,
    };
    const terminalAudition = reduceHostMirror(disconnectedMirrorState(), {
      type: 'jobStatusChanged',
      status: completedAudition,
    });
    const completedJob = reduceHostMirror(
      reduceHostMirror(disconnectedMirrorState(), {
        type: 'jobStatusChanged',
        status: runningRender,
      }),
      { type: 'jobStatusChanged', status: completedRender },
    );
    const untrackedForeground = reduceHostMirror(disconnectedMirrorState(), {
      type: 'foregroundJobChanged',
      jobId: 'audition:1',
    });
    const clearedForeground = reduceHostMirror(untrackedForeground, {
      type: 'jobStatusChanged',
      status: audition,
    });

    // Act / Assert: terminal states cannot roll back and auditions never hold the foreground
    expect(
      reduceHostMirror(terminalAudition, {
        type: 'foregroundJobChanged',
        jobId: 'audition:1',
      }),
    ).toBe(terminalAudition);
    expect(reduceHostMirror(terminalAudition, { type: 'jobStatusChanged', status: audition })).toBe(
      terminalAudition,
    );
    expect(
      reduceHostMirror(completedJob, { type: 'jobStatusChanged', status: runningRender }),
    ).toBe(completedJob);
    expect(clearedForeground.foregroundJobId).toBeNull();
    expect(clearedForeground.jobsById['audition:1']).toEqual(audition);
  });

  it.each(['project', 'session'] as const)(
    'shares bootstrap data only within the same %s scope',
    (scope) => {
      const api = createFakeNativeApi();
      const store = createSessionStore();
      const workspace = createWorkspaceActions(store.updateView, null);
      const mirror = () => store.getState().mirror;
      store.dispatchHostEvent({ type: 'bootstrapped', boot: structuredClone(api.bootstrapState) });
      const original = mirror();
      workspace.setLowerHeight(420);

      store.dispatchHostEvent({ type: 'bootstrapped', boot: structuredClone(api.bootstrapState) });
      expect(mirror().readModel).toBe(original.readModel);
      expect(store.getState().view.workspace.lower.height).toBe(420);

      const boot = structuredClone(selectBoot(mirror())!);
      boot.canonical.sequence += 1;
      if (scope === 'project') {
        boot.canonical.projectId = 'other-project';
        boot.projectState.activeProjectId = 'other-project';
      } else boot.canonical.session.sessionId = 'other-session';
      store.dispatchHostEvent({
        type: 'projectActivated',
        activation: {
          canonical: boot.canonical,
          projectState: boot.projectState,
          recovered: boot.recovered,
        },
      });

      expect(mirror().readModel!.tracksById).not.toBe(original.readModel!.tracksById);
      expect(mirror().readModel!.session.arrangement.timebase).not.toBe(
        original.readModel!.session.arrangement.timebase,
      );
      expect(store.getState().view.workspace.lower.height).toBe(360);
    },
  );

  it('preserves unchanged entities and indexes through editing, reordering, deletion and undo', () => {
    const api = createFakeNativeApi();
    const store = createSessionStore();
    const session = structuredClone(api.bootstrapState.canonical.session);
    const track = (id: string): Track => ({
      id: asTrackId(id),
      name: id,
      kind: 'instrument',
      gainDb: 0,
      pan: 0,
      effects: [],
      panLaw: 'equalPower',
      externalAudioSourceTrackIds: [],
    });
    const clip = (id: string): MidiClip => ({
      id: asClipId(id),
      trackId: asTrackId(id),
      name: id,
      startTick: 0,
      durationTicks: 960,
      muted: false,
      loopEnabled: false,
      notes: [
        {
          id: `note:${id}`,
          note: 60,
          startTick: 0,
          durationTicks: 120,
          velocity: 80,
          channel: 0,
          lyric: 'la',
        },
      ],
      events: [],
      instrumentControlEvents: [],
    });
    session.arrangement.tracks = [track('a'), track('b')];
    session.arrangement.midiClips = [clip('a'), clip('b')];
    store.dispatchHostEvent({
      type: 'bootstrapped',
      boot: { ...api.bootstrapState, canonical: { ...api.bootstrapState.canonical, session } },
    });
    const mirror = () => store.getState().mirror;
    const accepted = () => selectSession(mirror())!;
    const accept = (next: CreativeSession) =>
      store.dispatchHostEvent({
        type: 'canonicalChanged',
        canonical: api.mutationResult(next).canonical,
      });
    const original = store.getState();
    const incoming = structuredClone(session);
    incoming.arrangement.revision += 1;
    incoming.arrangement.midiClips[0]!.notes[0]!.note = 64;
    delete incoming.arrangement.midiClips[0]!.notes[0]!.lyric;

    accept(incoming);

    const edited = store.getState();
    expect(accepted()).toStrictEqual(incoming);
    expect(session.arrangement.midiClips[0]!.notes[0]!.note).toBe(60);
    expect(accepted().arrangement.timebase).toBe(session.arrangement.timebase);
    expect(accepted().arrangement.tracks).toBe(session.arrangement.tracks);
    expect(accepted().arrangement.midiClips[1]).toBe(session.arrangement.midiClips[1]);
    expect(edited.view).toBe(original.view);
    const readModel = () => mirror().readModel!;
    const originalReadModel = original.mirror.readModel!;
    expect(readModel().tracksById).toBe(originalReadModel.tracksById);
    expect(readModel().clipsByTrack.get(asTrackId('b'))).toBe(
      originalReadModel.clipsByTrack.get(asTrackId('b')),
    );
    expect(readModel().midiClipsById.get(asClipId('a'))).toBe(accepted().arrangement.midiClips[0]);
    expect(readModel().dependencyKey).toBe(originalReadModel.dependencyKey);

    const edit = accepted();
    const reordered = structuredClone(edit);
    reordered.arrangement.tracks.reverse();
    reordered.arrangement.midiClips.reverse();
    accept(reordered);
    expect(accepted()).toStrictEqual(reordered);
    expect(accepted().arrangement.midiClips[0]).toBe(session.arrangement.midiClips[1]);
    expect(accepted().arrangement.midiClips[1]).toBe(edit.arrangement.midiClips[0]);

    const deleted = structuredClone(reordered);
    deleted.arrangement.midiClips.splice(0, 1);
    createWorkspaceActions(store.updateView, null).openMidiEditor(asClipId('b'));
    accept(deleted);
    expect(readModel().midiClipsById.has(asClipId('b'))).toBe(false);
    expect(readModel().clipsByTrack.has(asTrackId('b'))).toBe(false);
    expect(store.getState().view.workspace.lower.view).toBe('closed');

    accept(structuredClone(session));
    expect(accepted()).toStrictEqual(session);
    expect(readModel().midiClipsById.get(asClipId('b'))).toBeDefined();
    expect(readModel().midiClipsById.get(asClipId('a'))!.notes[0]!.lyric).toBe('la');
  });

  it('keeps linked Score diagnostics for the active project only', () => {
    const state = bootstrapped(createFakeNativeApi().bootstrapState);
    const projectId = selectBoot(state)!.projectState.activeProjectId;
    const report = (from: HostMirrorState, status: ScoreSyncStatus) =>
      reduceHostMirror(from, { type: 'scoreSyncChanged', status });

    expect(
      report(state, {
        state: 'failed',
        projectId: 'other-project',
        diagnostics: [
          { severity: 'error', path: 'meta.title', message: 'wrong project', line: 1, column: 1 },
        ],
      }),
    ).toBe(state);

    const failed = report(state, {
      state: 'failed',
      projectId,
      path: 'C:/music/song/score.yaml',
      diagnostics: [
        {
          severity: 'error',
          path: 'instruments.lead.voices',
          message: 'unknown field',
          line: 12,
          column: 5,
        },
      ],
    });
    expect(failed.scoreSync?.state).toBe('failed');
    expect(failed.scoreSync?.diagnostics?.[0]?.line).toBe(12);

    const synced = report(failed, {
      state: 'synced',
      projectId,
      path: 'C:/music/song/score.yaml',
      sequence: 4,
    });
    expect(synced.scoreSync).toEqual({
      state: 'synced',
      projectId,
      path: 'C:/music/song/score.yaml',
      sequence: 4,
    });
    expect(report(synced, { state: 'unlinked', projectId }).scoreSync?.state).toBe('unlinked');
  });

  it('accepts only newer canonical state for the active project', () => {
    const boot = createFakeNativeApi().bootstrapState;
    const state = bootstrapped(boot);
    expect(canonicalAcceptance(state, boot.canonical)).toBe('already-current');
    expect(
      canonicalAcceptance(state, { ...boot.canonical, projectId: 'other', sequence: 99 }),
    ).toBe('rejected');
    expect(canonicalAcceptance(disconnectedMirrorState(), boot.canonical)).toBe('rejected');
    expect(
      canonicalAcceptance(state, { ...boot.canonical, sequence: boot.canonical.sequence - 1 }),
    ).toBe('rejected');
    const newer = { ...boot.canonical, sequence: boot.canonical.sequence + 1 };
    const updated = reduceHostMirror(state, { type: 'canonicalChanged', canonical: newer });
    expect(selectCanonical(updated)).toEqual(newer);
    const again = reduceHostMirror(updated, { type: 'bootstrapped', boot });
    expect(selectCanonical(again)).toEqual(newer);
  });

  it('preserves the activation when its response and an older list arrive later', () => {
    const boot = createFakeNativeApi().bootstrapState;
    const projectId = 'project:new';
    const activation = {
      canonical: { ...boot.canonical, projectId, sequence: boot.canonical.sequence + 1 },
      projectState: { ...boot.projectState, activeProjectId: projectId },
      recovered: boot.recovered,
    };
    const activate = (from: HostMirrorState) =>
      reduceHostMirror(from, { type: 'projectActivated', activation });
    const active = activate(bootstrapped(boot));
    expect(activate(active)).toBe(active);
    const listed = reduceHostMirror(active, {
      type: 'projectListChanged',
      projectState: boot.projectState,
    });
    expect(selectBoot(listed)?.projectState.activeProjectId).toBe(projectId);
    expect(selectCanonical(listed)).toEqual(activation.canonical);
    expect(
      canonicalAcceptance(listed, {
        ...boot.canonical,
        sequence: activation.canonical.sequence + 1,
      }),
    ).toBe('rejected');
  });
});
