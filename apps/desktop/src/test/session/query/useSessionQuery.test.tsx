// @vitest-environment jsdom
import { act, cleanup, renderHook, waitFor } from '@testing-library/react';
import { useMemo, type ReactNode } from 'react';
import { afterEach, expect, it, vi } from 'vitest';
import type {
  AudioClip,
  CreativeSession,
  EffectDevice,
  HistoryDiff,
  HistoryList,
  MissingDependency,
  RevisionMeta,
  Track,
  Vst3Plugin,
} from '@/model/generated';
import { asAssetId, asClipId, asDeviceId, asTrackId } from '@/model/ids';
import { resolveHistorySelection } from '@/model/revision-rows';
import { defaultSession } from '@/native/preview/fixtures';
import { selectBoot, selectSession } from '@/session/mirror/selectors';
import { historyDiffTarget } from '@/session/query/keys';
import { useInstrumentMidiInspection } from '@/session/query/useInstrumentMidiInspection';
import { useSessionQuery } from '@/session/query/useSessionQuery';
import { useView } from '@/session/session-context';
import { createFakeNativeApi, type FakeNativeApi } from '@/test/support/fake-native-api';
import { createTestSession, TestSessionProvider } from '@/test/support/session-provider';

afterEach(cleanup);

function setup(projectSession: CreativeSession = defaultSession(), api = createFakeNativeApi()) {
  const session = createTestSession(api, { session: projectSession });
  const mirror = () => session.store.getState().mirror;
  const accept = (edit: (next: CreativeSession) => void) => {
    const next = structuredClone(selectSession(mirror())!);
    edit(next);
    session.store.dispatchHostEvent({
      type: 'canonicalChanged',
      canonical: api.mutationResult(next).canonical,
    });
  };
  const wrapper = ({ children }: { children: ReactNode }) => (
    <TestSessionProvider api={api} session={session}>
      {children}
    </TestSessionProvider>
  );
  return { api, session, mirror, accept, wrapper };
}

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (cause: Error) => void;
  const promise = new Promise<T>((done, fail) => {
    resolve = done;
    reject = fail;
  });
  return { promise, resolve, reject };
}

function instrumentSession(): CreativeSession {
  const session = defaultSession();
  const track: Track = {
    id: asTrackId('keys'),
    name: 'Keys',
    kind: 'instrument',
    gainDb: 0,
    pan: 0,
    effects: [],
    panLaw: 'equalPower',
    externalAudioSourceTrackIds: [],
  };
  session.arrangement.tracks = [track, { ...track, id: asTrackId('other') }];
  session.arrangement.midiClips = session.arrangement.tracks.map(({ id }) => ({
    id: asClipId(`clip:${id}`),
    trackId: id,
    name: 'MIDI',
    startTick: 0,
    durationTicks: 960,
    notes: [],
    events: [],
    instrumentControlEvents: [],
    muted: false,
    loopEnabled: false,
  }));
  return session;
}

it('shares concurrent MIDI inspection and only invalidates the affected Track', async () => {
  const { api, accept, wrapper } = setup(instrumentSession());
  const inspect = vi.spyOn(api, 'getInstrumentMidiSettings');
  const { result } = renderHook(
    () => [
      useInstrumentMidiInspection(asTrackId('keys')),
      useInstrumentMidiInspection(asTrackId('keys')),
    ],
    { wrapper },
  );
  await waitFor(() => expect(result.current[0]?.inspection?.trackId).toBe('keys'));
  expect(result.current[0]?.inspection).toBe(result.current[1]?.inspection);
  expect(inspect).toHaveBeenCalledTimes(1);
  const note = { note: 60, velocity: 90, channel: 1, startTick: 0, durationTicks: 120 };

  await act(async () => {
    accept((next) => {
      next.arrangement.tracks[0]!.gainDb = -6;
      next.arrangement.midiClips[1]!.notes.push({ ...note, id: 'other-note' });
    });
  });
  expect(inspect).toHaveBeenCalledTimes(1);

  act(() => {
    accept((next) => {
      next.arrangement.midiClips[0]!.notes.push({ ...note, id: 'keys-note' });
    });
  });
  await waitFor(() => expect(inspect).toHaveBeenCalledTimes(2));
});

it.each(['host', 'session', 'session return'] as const)(
  'discards a pending read across a %s change and allows retry after failure',
  async (change) => {
    const { session, mirror, wrapper } = setup();
    const old = deferred<number>();
    const next = deferred<number>();
    const load = vi
      .fn<() => Promise<number>>()
      .mockReturnValueOnce(old.promise)
      .mockReturnValueOnce(next.promise)
      .mockResolvedValue(3);
    const { result, rerender } = renderHook(
      ({ revision }) => {
        const request = useMemo(() => ({ key: 'read', inputs: [revision], load }), [revision]);
        return useSessionQuery<number>(request);
      },
      { initialProps: { revision: 0 }, wrapper },
    );
    await waitFor(() => expect(load).toHaveBeenCalledTimes(1));

    act(() => {
      const { store } = session;
      if (change === 'host')
        store.dispatchHostEvent({
          type: 'hostConnectionChanged',
          state: {
            ...mirror().hostConnection,
            generation: mirror().hostConnection.generation + 1,
          },
          bootstrap: null,
          error: null,
        });
      else {
        const boot = structuredClone(selectBoot(mirror())!);
        const originalId = boot.canonical.session.sessionId;
        boot.canonical.session.sessionId = 'new-session';
        boot.canonical.sequence += 1;
        store.dispatchHostEvent({ type: 'bootstrapped', boot });
        if (change === 'session return') {
          const returned = structuredClone(boot);
          returned.canonical.session.sessionId = originalId;
          returned.canonical.sequence += 1;
          store.dispatchHostEvent({ type: 'bootstrapped', boot: returned });
        }
      }
    });
    await waitFor(() => expect(load).toHaveBeenCalledTimes(2));
    await act(async () => old.resolve(1));
    expect(result.current.data).toBeNull();
    await act(async () => next.reject(new Error('Read failed')));
    expect(result.current.error).toBe('Read failed');
    rerender({ revision: 1 });
    await waitFor(() => expect(result.current.data).toBe(3));
    expect(result.current.error).toBeNull();
  },
);

function vst3Source(effect: EffectDevice | undefined): Vst3Plugin {
  if (effect?.source.type !== 'vst3') throw new Error('expected a VST3 effect');
  return effect.source;
}

function missingCalls(api: FakeNativeApi) {
  return api.calls.filter((call) => call === 'getMissingDependencies').length;
}

it('reloads missing dependencies for reference changes and explicit refreshes, without reacting to ordinary edits', async () => {
  const track: Track = {
    id: asTrackId('track:a'),
    name: 'A',
    kind: 'audio',
    gainDb: 0,
    pan: 0,
    effects: [],
    panLaw: 'equalPower',
    externalAudioSourceTrackIds: [],
  };
  const clip: AudioClip = {
    id: asClipId('clip:a'),
    trackId: track.id,
    name: 'A',
    assetId: asAssetId('asset:a'),
    startTick: 0,
    sourceRange: { start: 0, end: 48000 },
    sourceSampleRate: 48000,
    timelineDuration: { frames: 48000, sampleRate: 48000 },
    gainDb: 0,
    pan: 0,
    fadeIn: { frames: 0, sampleRate: 48000 },
    fadeOut: { frames: 0, sampleRate: 48000 },
    fadeShape: 'equalPower',
    muted: false,
    loopEnabled: false,
    takeVariant: 'raw',
  };
  const initialSession = defaultSession();
  initialSession.arrangement.tracks = [track];
  initialSession.arrangement.audioClips = [clip];
  const { api, session, mirror, accept, wrapper } = setup(initialSession);
  const { result } = renderHook(() => useSessionQuery('missingDependencies'), { wrapper });
  await waitFor(() => expect(result.current.data).not.toBeNull());
  const initial = missingCalls(api);
  const edit = async (change: (next: CreativeSession) => void) => {
    await act(async () => accept(change));
  };

  await edit((next) => {
    next.arrangement.tracks[0]!.gainDb = -6;
    next.arrangement.audioClips[0]!.startTick = 960;
  });
  act(() => {
    session.store.dispatchHostEvent({
      type: 'projectListChanged',
      projectState: structuredClone(selectBoot(mirror())!.projectState),
    });
    session.actions.workspace.setLowerHeight(400);
  });
  expect(missingCalls(api)).toBe(initial);

  await edit((next) => {
    next.arrangement.audioClips[0]!.assetId = asAssetId('asset:b');
  });
  expect(missingCalls(api)).toBe(initial + 1);
  await edit((next) => {
    next.arrangement.audioClips[0]!.name = 'Renamed';
  });
  expect(missingCalls(api)).toBe(initial + 2);
  const source = {
    type: 'vst3' as const,
    path: 'effect.vst3',
    parameterValues: [0.5],
    disabledPlaceholder: false,
  };
  const effect: EffectDevice = {
    id: asDeviceId('effect:1'),
    name: 'Effect',
    bypassed: false,
    source,
  };
  await edit((next) => {
    next.arrangement.tracks[0]!.effects = [effect];
  });
  expect(missingCalls(api)).toBe(initial + 3);
  await edit((next) => {
    vst3Source(next.arrangement.tracks[0]!.effects[0]).parameterValues[0] = 0.75;
  });
  expect(missingCalls(api)).toBe(initial + 3);
  await edit((next) => {
    vst3Source(next.arrangement.tracks[0]!.effects[0]).disabledPlaceholder = true;
  });
  expect(missingCalls(api)).toBe(initial + 4);
  await edit((next) => {
    next.arrangement.mixer.masterEffects = [{ ...effect, id: asDeviceId('effect:master') }];
  });
  expect(missingCalls(api)).toBe(initial + 5);
  await edit((next) => {
    next.arrangement.mixer.buses = [
      {
        id: 'bus:1',
        name: 'Bus',
        kind: 'group',
        gainDb: 0,
        pan: 0,
        panLaw: 'equalPower',
        effects: [{ ...effect, id: asDeviceId('effect:bus') }],
      },
    ];
  });
  expect(missingCalls(api)).toBe(initial + 6);
  await edit((next) => {
    vst3Source(next.arrangement.mixer.buses[0]!.effects[0]).path = 'replaced.vst3';
  });
  expect(missingCalls(api)).toBe(initial + 7);
  await edit((next) => {
    next.arrangement.tracks[0]!.effects.push({
      id: asDeviceId('effect:native'),
      name: 'EQ',
      bypassed: false,
      source: { type: 'internal', effectType: { kind: 'eq' }, params: {} },
    });
  });
  expect(missingCalls(api)).toBe(initial + 7);
  await edit((next) => {
    next.arrangement.tracks.push({
      ...track,
      id: asTrackId('track:keys'),
      kind: 'instrument',
      instrument: {
        id: asDeviceId('instrument:1'),
        name: 'Synth',
        bypassed: false,
        midi: { transposeSemitones: 0, playableNotes: null, keyswitches: [] },
        source,
      },
    });
  });
  expect(missingCalls(api)).toBe(initial + 8);

  api.setResponse('relinkMissingDependency', () =>
    api.mutationResult(structuredClone(selectSession(mirror())!)),
  );
  const missing: MissingDependency = {
    kind: 'file',
    id: clip.id,
    name: clip.name,
    path: 'old.wav',
    assetId: clip.assetId,
    usedBy: [],
  };
  await act(() => session.actions.missing.relink(missing, 'new.wav'));
  expect(missingCalls(api)).toBe(initial + 9);

  api.missing = [{ ...missing, path: 'missing.wav' }];
  await edit((next) => {
    next.sessionId = 'replacement-session';
  });
  expect(missingCalls(api)).toBe(initial + 10);
  expect(result.current.data).toStrictEqual(api.missing);
});

it('follows the History head and reads each diff once', async () => {
  const rev = (number: number, origin: RevisionMeta['origin']): RevisionMeta => ({
    number,
    createdAtMs: 1_700_000_000_000 + number * 1000,
    origin,
    action: 'edit',
  });
  const entries = [rev(1, 'person'), rev(2, 'agent'), rev(3, 'agent')];
  const list: HistoryList = { entries, head: 3, scoreBase: null };
  const diffSpy = vi.fn(async (params: { to: number }): Promise<HistoryDiff> => ({
    from: entries[0]!,
    to: entries[params.to - 1]!,
    ppq: 960,
    changes: [],
    groups: [],
  }));
  const { api, session, wrapper } = setup();
  api.setResponse('listHistory', list);
  api.setResponse('diffHistory', diffSpy);
  renderHook(
    () => {
      const { data } = useSessionQuery('historyList');
      const expandedRuns = useView((view) => view.historyUi.expandedRuns);
      const selectedRowId = useView((view) => view.historyUi.selectedRowId);
      const { selectedRow } = resolveHistorySelection(data, { expandedRuns, selectedRowId });
      useSessionQuery(historyDiffTarget(selectedRow));
    },
    { wrapper },
  );
  const { history } = session.actions;

  // The collapsed run of the head is selected first.
  await waitFor(() => expect(diffSpy).toHaveBeenLastCalledWith({ from: 1, to: 3 }));

  act(() => history.toggleRun('run:2'));
  await waitFor(() => expect(diffSpy).toHaveBeenLastCalledWith({ from: 'previous', to: 3 }));
  act(() => history.selectRow('rev:2'));
  await waitFor(() => expect(diffSpy).toHaveBeenLastCalledWith({ from: 'previous', to: 2 }));
  // The initial revision has nothing to compare with, and rev:2 is already read.
  act(() => history.selectRow('rev:1'));
  act(() => history.selectRow('rev:2'));
  expect(diffSpy).toHaveBeenCalledTimes(3);
});

it('does not rerender a Host query when only the History head advances', async () => {
  // Arrange
  const { session, mirror, wrapper } = setup();
  let renders = 0;
  const { result } = renderHook(
    () => {
      renders += 1;
      return useSessionQuery('catalogPlugins');
    },
    { wrapper },
  );
  await waitFor(() => expect(result.current.data).not.toBeNull());
  const settled = renders;

  // Act
  act(() => {
    const boot = structuredClone(selectBoot(mirror())!);
    boot.canonical.sequence += 1;
    boot.canonical.history.head.number += 1;
    session.store.dispatchHostEvent({ type: 'canonicalChanged', canonical: boot.canonical });
  });

  // Assert
  expect(renders).toBe(settled);
});

it('stays idle while disabled and loads when enabled', async () => {
  // Arrange
  const { api, wrapper } = setup();
  const listPlugins = vi.spyOn(api, 'listPlugins');
  const { result, rerender } = renderHook(
    ({ enabled }) => useSessionQuery('catalogPlugins', { enabled }),
    { initialProps: { enabled: false }, wrapper },
  );

  // Act / Assert: disabled query does not load or report loading
  await act(async () => undefined);
  expect(result.current.loading).toBe(false);
  expect(result.current.data).toBeNull();
  expect(listPlugins).not.toHaveBeenCalled();

  // Act / Assert: enabling starts the read once
  rerender({ enabled: true });
  await waitFor(() => expect(result.current.data).not.toBeNull());
  expect(result.current.loading).toBe(false);
  expect(listPlugins).toHaveBeenCalledOnce();
});

it('does not refetch when an equivalent custom request object is recreated', async () => {
  // Arrange
  const { wrapper } = setup();
  const load = vi.fn().mockResolvedValue('ok');
  const { result, rerender } = renderHook(
    ({ revision }: { revision: number }) => {
      const request = { key: 'unstable', inputs: ['same'], load };
      return useSessionQuery(revision >= 0 ? request : null);
    },
    { initialProps: { revision: 0 }, wrapper },
  );
  await waitFor(() => expect(result.current.data).toBe('ok'));

  // Act
  rerender({ revision: 1 });
  await act(async () => undefined);

  // Assert
  expect(load).toHaveBeenCalledOnce();
  expect(result.current.data).toBe('ok');
});

it('keeps the previous data while another custom query key loads', async () => {
  // Arrange
  const { wrapper } = setup();
  const first = deferred<string>();
  const second = deferred<string>();
  const load = vi.fn((key: string) => (key === 'first' ? first.promise : second.promise));
  const { result, rerender } = renderHook(
    ({ key }: { key: string }) =>
      useSessionQuery(
        useMemo(() => ({ key, inputs: [], load: () => load(key) }), [key]),
        { keepPrevious: true },
      ),
    { initialProps: { key: 'first' }, wrapper },
  );
  await waitFor(() => expect(load).toHaveBeenCalledWith('first'));
  await act(async () => first.resolve('old'));

  // Act
  rerender({ key: 'second' });

  // Assert: previous data stays visible and the new key is loading
  expect(result.current.data).toBe('old');
  expect(result.current.loading).toBe(true);
  await act(async () => second.resolve('new'));
  await waitFor(() => expect(result.current.data).toBe('new'));
  expect(result.current.loading).toBe(false);
});

it('drops retained data when the Project scope changes', async () => {
  // Arrange
  const { session, mirror, wrapper } = setup();
  const first = deferred<string>();
  const second = deferred<string>();
  let loads = 0;
  const load = vi.fn(() => (++loads === 1 ? first.promise : second.promise));
  const request = { key: 'scoped', inputs: [], load };
  const { result } = renderHook(() => useSessionQuery(request, { keepPrevious: true }), {
    wrapper,
  });
  await waitFor(() => expect(load).toHaveBeenCalledTimes(1));
  await act(async () => first.resolve('project A data'));
  await waitFor(() => expect(result.current.data).toBe('project A data'));

  // Act: switch to another Project while its read is pending
  act(() => {
    const boot = structuredClone(selectBoot(mirror())!);
    session.store.dispatchHostEvent({
      type: 'projectActivated',
      activation: {
        canonical: {
          ...boot.canonical,
          projectId: 'project:b',
          sequence: boot.canonical.sequence + 1,
        },
        projectState: { ...boot.projectState, activeProjectId: 'project:b' },
        recovered: boot.recovered,
      },
    });
  });

  // Assert: Project A data never appears in Project B
  expect(result.current.data).toBeNull();
  expect(result.current.loading).toBe(true);
  await waitFor(() => expect(load).toHaveBeenCalledTimes(2));
  await act(async () => second.resolve('project B data'));
  await waitFor(() => expect(result.current.data).toBe('project B data'));
});

it('drops retained data after a query target becomes null', async () => {
  // Arrange
  const { wrapper } = setup();
  const first = deferred<string>();
  const second = deferred<string>();
  const { result, rerender } = renderHook(
    ({ target }: { target: 'first' | 'second' | null }) => {
      const request = useMemo(
        () =>
          target === null
            ? null
            : {
                key: target,
                inputs: [],
                load: () => (target === 'first' ? first.promise : second.promise),
              },
        [target],
      );
      return useSessionQuery(request, { keepPrevious: true });
    },
    { initialProps: { target: 'first' as 'first' | 'second' | null }, wrapper },
  );
  await act(async () => first.resolve('old'));
  await waitFor(() => expect(result.current.data).toBe('old'));

  // Act: close the target, then open a different one
  rerender({ target: null });
  expect(result.current.data).toBeNull();
  rerender({ target: 'second' });

  // Assert: the closed query's data is not shown while the new one loads
  expect(result.current.data).toBeNull();
  expect(result.current.loading).toBe(true);
  await act(async () => second.resolve('new'));
  await waitFor(() => expect(result.current.data).toBe('new'));
});
