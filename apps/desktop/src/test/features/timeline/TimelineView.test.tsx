// @vitest-environment jsdom

import '@testing-library/jest-dom/vitest';
import { act, cleanup, fireEvent, renderHook, screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type {
  ArrangementMutationResult,
  AudioClip,
  AudioAnalysis,
  AudioClipMove,
  MidiClip,
  MidiEvent,
  RuntimeProjectionStatus,
  Track,
} from '@/model/generated';
import type { TransportStatus } from '@/model/generated';
import { useWaveformAnalyses } from '@/features/timeline/hooks/useWaveformAnalyses';
import { useClipInteractions } from '@/features/timeline/hooks/useClipInteractions';
import { TestSessionProvider } from '@/test/support/session-provider';
import { loadHistory } from '@/test/support/load-history';
import { renderWithSession } from '@/test/support/session-provider';
import {
  canonicalState,
  defaultHistory,
  defaultSession,
  defaultWork,
} from '@/native/preview/fixtures';
import { DEFAULT_TRACK_WORK } from '@/model/work';
import { asAssetId, asTrackId, asClipId } from '@/model/ids';
import { createFakeNativeApi, type FakeNativeApi } from '@/test/support/fake-native-api';
import type { TrackHeader } from '@/features/timeline/TrackHeader';
import { TRACK_HEADER_WIDTH } from '@/features/timeline/model/timeline-layout';
import { offGridAudioMoveSession, renderWorkspace } from '@/test/support/workspace';

const trackRenders = vi.hoisted((): string[] => []);
vi.mock('@/features/timeline/TrackHeader', async (importOriginal) => {
  const original = await importOriginal<{ TrackHeader: typeof TrackHeader }>();
  return {
    TrackHeader: (props: Parameters<typeof TrackHeader>[0]) => {
      trackRenders.push(props.track.id);
      return original.TrackHeader(props);
    },
  };
});

afterEach(cleanup);

function mergeTrack(id: string, kind: Track['kind']): Track {
  return {
    externalAudioSourceTrackIds: [],
    panLaw: 'equalPower',
    id: asTrackId(id),
    name: id,
    kind,
    gainDb: 0,
    pan: 0,
    effects: [],
  };
}

function mergeAudioClip(id: string, startTick: number, sourceStart: number): AudioClip {
  return {
    id: asClipId(id),
    name: id,
    trackId: asTrackId('track:audio'),
    assetId: asAssetId('asset:audio'),
    startTick,
    sourceRange: { start: sourceStart, end: sourceStart + 48_000 },
    sourceSampleRate: 48_000,
    timelineDuration: { frames: 48_000, sampleRate: 48_000 },
    gainDb: 0,
    pan: 0,
    fadeIn: { frames: 0, sampleRate: 48_000 },
    fadeOut: { frames: 0, sampleRate: 48_000 },
    fadeShape: 'equalPower',
    loopEnabled: false,
    muted: false,
    takeVariant: 'raw',
  };
}

function mergeMidiClip(
  id: string,
  startTick: number,
  durationTicks: number,
  noteId: string,
  noteStartTick: number,
  eventId: string,
  eventTick: number,
): MidiClip {
  const event: MidiEvent = {
    id: eventId,
    kind: 'controlChange',
    tick: eventTick,
    channel: 0,
    data1: 1,
    data2: 64,
  };
  return {
    instrumentControlEvents: [],
    id: asClipId(id),
    name: id,
    trackId: asTrackId('track:instrument'),
    startTick,
    durationTicks,
    notes: [
      {
        id: noteId,
        note: 60,
        startTick: noteStartTick,
        durationTicks: 120,
        velocity: 96,
        channel: 0,
      },
    ],
    events: [event],
    muted: false,
    loopEnabled: false,
  };
}

describe('TimelineView', () => {
  it('selects the created split clip when another track starts at the same tick', async () => {
    const session = defaultSession();
    const clip = mergeAudioClip('source', 0, 0);
    const api = createFakeNativeApi();
    const select = vi.fn();
    const next = structuredClone(session);
    next.arrangement.audioClips = [
      { ...clip, id: asClipId('unrelated'), trackId: asTrackId('other'), startTick: 960 },
      clip,
      { ...clip, id: asClipId('right'), startTick: 960 },
    ];
    const mutation = api.mutationResult(next);
    mutation.createdEntityIds.audioClips = ['right'];
    vi.spyOn(api, 'splitAudioClip').mockResolvedValue(mutation);
    const { result } = renderHook(
      () =>
        useClipInteractions({
          readSelectedClipIds: () => [],
          setSelectedClipIds: select,
          tool: 'select',
          pixelsPerTick: 0.1,
          snapTick: (tick) => tick,
          commit: async (operation) => operation,
          setSnapGuide: vi.fn(),
        }),
      {
        wrapper: ({ children }) => <TestSessionProvider api={api}>{children}</TestSessionProvider>,
      },
    );

    await act(async () => result.current.splitClip(clip, 960));

    expect(select).toHaveBeenCalledWith(['right']);
  });

  it('keeps the ruler aligned on scroll without rendering track rows', async () => {
    const session = defaultSession();
    session.arrangement.tracks.push(mergeTrack('track:audio', 'audio'));
    const { container } = renderWorkspace(createFakeNativeApi(), { session });
    await act(async () => undefined);
    const scroller = container.querySelector('[class*="scroller"]') as HTMLDivElement;
    trackRenders.length = 0;

    fireEvent.scroll(scroller, { target: { scrollTop: 140 } });

    expect(screen.getByLabelText('Timeline ruler')).toHaveStyle({
      transform: 'translate3d(0, 140px, 0)',
    });
    expect(trackRenders).toEqual([]);
  });

  it('publishes an in-flight waveform after a clip edit and releases removed assets', async () => {
    const api = createFakeNativeApi();
    let resolveAnalysis!: (analysis: AudioAnalysis) => void;
    const analyze = vi.fn(
      () =>
        new Promise<AudioAnalysis>((resolve) => {
          resolveAnalysis = resolve;
        }),
    );
    api.analyzeAsset = analyze;
    const clip = mergeAudioClip('clip:audio', 0, 0);
    const analysis: AudioAnalysis = {
      path: '',
      sampleRate: 48000,
      channels: 1,
      bitsPerSample: 16,
      samples: 48000,
      durationMs: 1000,
      peakDb: -3,
      truePeakDb: -3,
      rmsDb: -12,
      clippingSamples: 0,
      dynamicRangeDb: 9,
      zeroCrossings: 0,
      phaseCorrelation: null,
      spectrumPeakHz: null,
      waveform: [0.5],
    };
    function WaveformProbe({ clips }: { clips: AudioClip[] }) {
      const analyses = useWaveformAnalyses(clips);
      return <output data-testid="analyses">{JSON.stringify(analyses)}</output>;
    }
    const { rerender } = renderWithSession(<WaveformProbe clips={[clip]} />, { api });

    rerender(<WaveformProbe clips={[{ ...clip, startTick: 960 }]} />);
    await act(async () => resolveAnalysis(analysis));

    expect(analyze).toHaveBeenCalledTimes(1);
    expect(JSON.parse(screen.getByTestId('analyses').textContent!)[clip.assetId]).toEqual(analysis);

    rerender(<WaveformProbe clips={[]} />);
    expect(screen.getByTestId('analyses')).toHaveTextContent('{}');

    rerender(<WaveformProbe clips={[clip]} />);
    const resolveRemovedRequest = resolveAnalysis;
    rerender(<WaveformProbe clips={[]} />);
    rerender(<WaveformProbe clips={[clip]} />);
    await act(async () => resolveRemovedRequest(analysis));
    expect(screen.getByTestId('analyses')).toHaveTextContent('{}');
    await act(async () => resolveAnalysis(analysis));
    expect(JSON.parse(screen.getByTestId('analyses').textContent!)[clip.assetId]).toEqual(analysis);
    expect(analyze).toHaveBeenCalledTimes(3);
  });

  it('keeps loaded waveforms when another asset joins the clips', async () => {
    const api = createFakeNativeApi();
    const analysisFor = (assetId: string): AudioAnalysis => ({
      path: assetId,
      sampleRate: 48000,
      channels: 1,
      bitsPerSample: 16,
      samples: 48000,
      durationMs: 1000,
      peakDb: -3,
      truePeakDb: -3,
      rmsDb: -12,
      clippingSamples: 0,
      dynamicRangeDb: 9,
      zeroCrossings: 0,
      phaseCorrelation: null,
      spectrumPeakHz: null,
      waveform: [0.5],
    });
    const analyze = vi.fn(async (assetId: string) => analysisFor(assetId));
    api.analyzeAsset = analyze;
    const first = mergeAudioClip('clip:a', 0, 0);
    const second = { ...mergeAudioClip('clip:b', 960, 0), assetId: asAssetId('asset:audio:two') };
    function WaveformProbe({ clips }: { clips: AudioClip[] }) {
      const analyses = useWaveformAnalyses(clips);
      return <output data-testid="analyses">{JSON.stringify(analyses)}</output>;
    }
    const { rerender } = renderWithSession(<WaveformProbe clips={[first]} />, { api });
    await waitFor(() =>
      expect(JSON.parse(screen.getByTestId('analyses').textContent!)[first.assetId]).toEqual(
        analysisFor(first.assetId),
      ),
    );

    rerender(<WaveformProbe clips={[first, second]} />);

    await waitFor(() =>
      expect(JSON.parse(screen.getByTestId('analyses').textContent!)[second.assetId]).toEqual(
        analysisFor(second.assetId),
      ),
    );
    const analyses = JSON.parse(screen.getByTestId('analyses').textContent!);
    expect(analyses[first.assetId]).toEqual(analysisFor(first.assetId));
    expect(analyze).toHaveBeenCalledTimes(2);
    expect(analyze).toHaveBeenCalledWith(first.assetId);
    expect(analyze).toHaveBeenCalledWith(second.assetId);
  });

  it('limits concurrent waveform analyses and starts no more once the clips are gone', async () => {
    // Arrange
    const api = createFakeNativeApi();
    const finish: (() => void)[] = [];
    const analyze = vi.fn(
      () =>
        new Promise<AudioAnalysis>((resolve) => {
          finish.push(() => resolve({} as AudioAnalysis));
        }),
    );
    api.analyzeAsset = analyze;
    const clips = Array.from({ length: 8 }, (_, index) => ({
      ...mergeAudioClip(`clip:${index}`, 0, 0),
      assetId: asAssetId(`asset:${index}`),
    }));
    const { rerender } = renderHook((props) => useWaveformAnalyses(props), {
      initialProps: clips,
      wrapper: ({ children }) => <TestSessionProvider api={api}>{children}</TestSessionProvider>,
    });
    expect(analyze).toHaveBeenCalledTimes(4);

    // Act
    await act(async () => finish[0]!());
    const startedWhileShown = analyze.mock.calls.length;
    rerender([]);
    await act(async () => finish.forEach((resolve) => resolve()));

    // Assert
    expect(startedWhileShown).toBe(5);
    expect(analyze).toHaveBeenCalledTimes(5);
  });

  it('does not re-render the track rows when only the playhead moves', async () => {
    // Arrange
    const session = defaultSession();
    session.arrangement.tracks.push(mergeTrack('track:audio', 'audio'));
    session.arrangement.audioClips.push(mergeAudioClip('clip:audio', 0, 0));
    const api = createFakeNativeApi();
    const { session: testSession } = renderWorkspace(api, { session });
    await act(() => Promise.resolve());
    trackRenders.length = 0;

    // Act
    act(() => {
      testSession.actions.transport.seekLocally(1_920);
    });

    // Assert
    expect(testSession.store.getState().mirror.transportDisplayTick).toBe(1_920);
    expect(trackRenders).toEqual([]);
  });

  it('re-renders only the track whose clips are selected or edited', async () => {
    // Arrange
    const session = defaultSession();
    session.arrangement.tracks.push(
      mergeTrack('track:audio', 'audio'),
      mergeTrack('track:instrument', 'instrument'),
      mergeTrack('track:idle', 'instrument'),
    );
    session.arrangement.audioClips.push(mergeAudioClip('clip:audio', 0, 0));
    session.arrangement.midiClips.push(
      mergeMidiClip('clip:midi', 0, 960, 'note', 120, 'event', 100),
    );
    const api = createFakeNativeApi();
    const { session: testSession } = renderWorkspace(api, { session });
    await act(() => Promise.resolve());
    const { workspace } = testSession.actions;
    act(() => workspace.setSelection({ kind: 'clips', clipIds: [asClipId('clip:audio')] }));
    trackRenders.length = 0;

    // Act
    act(() =>
      workspace.setSelection({
        kind: 'clips',
        clipIds: [asClipId('clip:audio'), asClipId('clip:midi')],
      }),
    );
    const renderedBySelection = new Set(trackRenders);
    trackRenders.length = 0;
    const edited = structuredClone(session);
    edited.arrangement.midiClips[0]!.startTick = 960;
    act(() => {
      testSession.store.dispatchHostEvent({
        type: 'canonicalChanged',
        canonical: api.mutationResult(edited).canonical,
      });
    });

    // Assert
    expect(renderedBySelection).toEqual(new Set(['track:instrument']));
    expect(new Set(trackRenders)).toEqual(new Set(['track:instrument']));
  });

  it.each(['next', 'previous'] as const)(
    'merges adjacent Audio clips with the %s clip into the previous clip',
    async (direction) => {
      const session = defaultSession();
      session.arrangement.tracks.push(mergeTrack('track:audio', 'audio'));
      session.arrangement.audioClips.push(
        mergeAudioClip('clip:audio:first', 0, 0),
        mergeAudioClip('clip:audio:second', 1_920, 48_000),
      );
      const api = createFakeNativeApi();
      const merge = vi.spyOn(api, 'mergeAudioClips').mockResolvedValue(api.mutationResult(session));
      const { container } = renderWorkspace(api, { session });
      const selectedClipId = direction === 'next' ? 'clip:audio:first' : 'clip:audio:second';

      fireEvent.contextMenu(container.querySelector(`[data-clip-id="${selectedClipId}"]`)!);
      fireEvent.click(
        screen.getByRole('menuitem', {
          name: `Merge with ${direction === 'next' ? 'Next' : 'Previous'}`,
        }),
      );

      await waitFor(() =>
        expect(merge).toHaveBeenCalledWith('clip:audio:first', 'clip:audio:second'),
      );
    },
  );

  it.each(['next', 'previous'] as const)(
    'merges adjacent MIDI notes and events with the %s clip into the previous clip',
    async (direction) => {
      const session = defaultSession();
      session.arrangement.tracks.push(mergeTrack('track:instrument', 'instrument'));
      session.arrangement.midiClips.push(
        mergeMidiClip('clip:midi:first', 0, 960, 'note:first', 120, 'event:first', 100),
        mergeMidiClip('clip:midi:second', 960, 1_920, 'note:second', 60, 'event:second', 200),
      );
      const api = createFakeNativeApi();
      const merge = vi.spyOn(api, 'mergeMidiClips').mockResolvedValue(api.mutationResult(session));
      const { container } = renderWorkspace(api, { session });
      const selectedClipId = direction === 'next' ? 'clip:midi:first' : 'clip:midi:second';

      fireEvent.contextMenu(container.querySelector(`[data-clip-id="${selectedClipId}"]`)!);
      fireEvent.click(
        screen.getByRole('menuitem', {
          name: `Merge with ${direction === 'next' ? 'Next' : 'Previous'}`,
        }),
      );

      await waitFor(() =>
        expect(merge).toHaveBeenCalledWith('clip:midi:first', 'clip:midi:second'),
      );
    },
  );

  it('returns the playhead and timeline viewport to start on a transport discontinuity', async () => {
    const api = createFakeNativeApi();
    const { container } = renderWorkspace(api);
    const scroller = container.querySelector('[class*="scroller"]') as HTMLDivElement;
    Object.defineProperty(scroller, 'clientWidth', { configurable: true, value: 800 });

    api.emitTransportStatus({ timelineTick: 3_840, discontinuity: 2 });
    await waitFor(() => expect(scroller.scrollLeft).toBe(0));
    scroller.scrollLeft = 700;

    api.emitTransportStatus({ timelineTick: 0, discontinuity: 3 });

    await waitFor(() => expect(scroller.scrollLeft).toBe(0));
    await waitFor(() =>
      expect(container.querySelector('[class*="playhead"]')?.getAttribute('style')).toContain(
        `translate3d(${TRACK_HEADER_WIDTH}px`,
      ),
    );
  });

  it('marks inaudible tracks from canonical state while solo and mute edits are pending', async () => {
    // Arrange
    const session = defaultSession();
    const work = defaultWork();
    for (const [id, muted, solo] of [
      ['track:muted', true, false],
      ['track:soloed', false, true],
      ['track:other', false, false],
    ] as const) {
      work.tracks[asTrackId(id)] = { ...DEFAULT_TRACK_WORK, muted, solo };
      session.arrangement.tracks.push({
        externalAudioSourceTrackIds: [],
        panLaw: 'equalPower' as const,
        id: asTrackId(id),
        name: id,
        kind: 'instrument',
        gainDb: 0,
        pan: 0,
        effects: [],
      });
    }
    const api = createFakeNativeApi({
      bootstrapState: { canonical: canonicalState(session, work) },
    });
    const updateTrack = vi.spyOn(api, 'updateTrack');

    // Act
    const { container } = renderWorkspace(api, { session, work });

    // Assert
    const inaudible = [...container.querySelectorAll('[data-arrange-track][data-inaudible]')].map(
      (row) => row.getAttribute('data-track-id'),
    );
    expect(inaudible).toEqual(['track:muted', 'track:other']);

    for (const solo of [false, true]) {
      let resolveUpdate!: (result: ArrangementMutationResult) => void;
      updateTrack.mockImplementationOnce(
        () =>
          new Promise((resolve) => {
            resolveUpdate = resolve;
          }),
      );
      fireEvent.click(screen.getByRole('button', { name: 'Solo track:soloed' }));

      expect(screen.getByRole('button', { name: 'Solo track:soloed' })).toHaveAttribute(
        'aria-pressed',
        String(solo),
      );
      expect(container.querySelector('[data-track-id="track:soloed"]')).not.toHaveAttribute(
        'data-inaudible',
      );
      expect(
        container.querySelector('[data-track-id="track:other"]')?.hasAttribute('data-inaudible'),
      ).toBe(!solo);

      const next = structuredClone(work);
      next.tracks[asTrackId('track:soloed')]!.solo = solo;
      await act(async () => resolveUpdate(api.mutationResult(session, {}, next)));
      expect(
        container.querySelector('[data-track-id="track:other"]')?.hasAttribute('data-inaudible'),
      ).toBe(solo);
    }

    updateTrack.mockImplementationOnce(() => new Promise(() => undefined));
    fireEvent.click(screen.getByRole('button', { name: 'Mute track:soloed' }));
    expect(screen.getByRole('button', { name: 'Mute track:soloed' })).toHaveAttribute(
      'aria-pressed',
      'true',
    );
    expect(container.querySelector('[data-track-id="track:soloed"]')).not.toHaveAttribute(
      'data-inaudible',
    );
  });

  it('seeks the native timeline from the musical ruler', () => {
    const api = createFakeNativeApi();
    renderWorkspace(api);
    const ruler = screen.getByLabelText('Timeline ruler');
    Object.defineProperty(ruler, 'getBoundingClientRect', {
      value: () => ({ left: 0, width: 1472, top: 0, bottom: 30, right: 1472, height: 30 }),
    });

    fireEvent.pointerDown(ruler, { clientX: 92 });

    expect(api.calls).toContain('seekTimeline');
  });

  it('scrolls the tracks a small fixed distance per mouse-wheel notch', () => {
    // Arrange
    const { container } = renderWorkspace(createFakeNativeApi());
    const scroller = container.querySelector('[class*="scroller"]') as HTMLDivElement;

    // Act
    const wheel = new WheelEvent('wheel', { deltaY: 100, cancelable: true, bubbles: true });
    scroller.dispatchEvent(wheel);

    // Assert
    expect(wheel.defaultPrevented).toBe(true);
    expect(scroller.scrollTop).toBe(40);
  });

  it('keeps the timeline view following the playhead during playback', async () => {
    // At 120 bpm / ppq 960 the playhead advances 1,920 ticks (48 px at 0.025
    // px/tick) per second; with an 800 px viewport the follow line sits at 256 px.
    vi.useFakeTimers({ toFake: ['requestAnimationFrame', 'performance'] });
    try {
      const api = createFakeNativeApi();
      const { container } = renderWorkspace(api);
      const scroller = container.querySelector('[class*="scroller"]') as HTMLDivElement;
      Object.defineProperty(scroller, 'clientWidth', { configurable: true, value: 800 });
      Object.defineProperty(scroller, 'scrollWidth', { configurable: true, value: 2_000 });

      await act(async () => {
        api.emitTransportStatus({ state: 'playing', timelineTick: 8_000, discontinuity: 1 });
      });
      await act(async () => {
        await vi.advanceTimersByTimeAsync(500);
      });
      // The seek jump alone leaves the view at 139 px; playback has moved it further.
      expect(scroller.scrollLeft).toBeGreaterThan(150);

      // A manual scroll pauses the follow while the playhead stays in view.
      // jsdom does not fire scroll events for programmatic scrollLeft
      // assignments, so the event the browser would have raised for the follow
      // scroll is dispatched first, then the manual one.
      scroller.dispatchEvent(new Event('scroll'));
      scroller.scrollLeft = 0;
      scroller.dispatchEvent(new Event('scroll'));
      await act(async () => {
        await vi.advanceTimersByTimeAsync(500);
      });
      expect(scroller.scrollLeft).toBe(0);

      // Once the playhead leaves the viewport the follow resumes automatically.
      // Extrapolation is clamped to half a second, so playback progress arrives
      // through the next Host transport status.
      await act(async () => {
        api.emitTransportStatus({ state: 'playing', timelineTick: 30_000, discontinuity: 1 });
      });
      await act(async () => {
        await vi.advanceTimersByTimeAsync(500);
      });
      expect(scroller.scrollLeft).toBeGreaterThan(0);
    } finally {
      vi.useRealTimers();
    }
  });

  it('draws the take the transport is recording over the lanes', async () => {
    // Arrange
    const session = defaultSession();
    session.arrangement.tracks.push(mergeTrack('track:audio', 'audio'));
    const api = createFakeNativeApi();
    renderWorkspace(api, { session });

    // Act
    await act(async () => {
      api.emitTransportStatus({
        state: 'playing',
        recordingPhase: 'recording',
        recordingStartTick: 960,
        recordingPassOrdinal: 2,
        armedTrackIds: [asTrackId('track:audio')],
        discontinuity: 1,
      });
    });

    // Assert
    expect(screen.getByText('RECORDING · track:audio · PASS 2')).toBeInTheDocument();

    // Act
    await act(async () => {
      api.emitTransportStatus({ state: 'playing', recordingPhase: 'idle', discontinuity: 2 });
    });

    // Assert
    expect(screen.queryByText('RECORDING · track:audio · PASS 2')).not.toBeInTheDocument();
  });

  it('keeps an unavailable clip on the timeline and labels its missing source', async () => {
    const session = defaultSession();
    const assetId = asAssetId('asset:018f85b9-5fe1-7ef2-91d8-e6b4e665d41a');
    session.arrangement.tracks.push({
      externalAudioSourceTrackIds: [],
      panLaw: 'equalPower' as const,
      id: asTrackId('track:audio'),
      name: 'Audio',
      kind: 'audio',
      gainDb: 0,
      pan: 0,
      effects: [],
    });
    session.arrangement.audioClips.push({
      id: asClipId('clip:missing'),
      name: 'Lost Take',
      trackId: asTrackId('track:audio'),
      assetId,
      startTick: 0,
      sourceRange: { start: 0, end: 48_000 },
      sourceSampleRate: 48_000,
      timelineDuration: { frames: 48_000, sampleRate: 48_000 },
      gainDb: 0,
      pan: 0,
      fadeIn: { frames: 0, sampleRate: 48_000 },
      fadeOut: { frames: 0, sampleRate: 48_000 },
      loopEnabled: false,
      muted: false,
      fadeShape: 'equalPower',
      takeVariant: 'raw',
    });
    const api = createFakeNativeApi({ bootstrapState: { canonical: canonicalState(session) } });
    const status: TransportStatus = {
      state: 'stopped',
      revision: session.arrangement.revision,
      timelineTick: 0,
      timelineSample: 0,
      audioClockSample: 0,
      sampleRate: 48_000,
      appliedCommandSequence: 1,
      recordingPhase: 'idle',
      recordingStartTick: 0,
      recordingPassOrdinal: 0,
      armedTrackIds: [],
      instrumentFaults: [],
      clockGeneration: 1,
      discontinuity: 1,
    };
    const runtimeProjectionStatus = {
      ...api.runtimeProjection,
      activeDiagnostics: {
        unavailableClipIds: [asClipId('clip:missing')],
        missingDeviceIds: [],
        quarantinedDeviceIds: [],
      },
    } satisfies RuntimeProjectionStatus;
    api.onTransportStatus = (callback) => {
      queueMicrotask(() => callback(status));
      return () => undefined;
    };

    api.emitRuntimeProjectionStatus(runtimeProjectionStatus);
    renderWorkspace(api, { session });

    expect(
      await screen.findByText(/Playback continues without 1 missing source/),
    ).toBeInTheDocument();
    expect(await screen.findByText('Lost Take')).toBeInTheDocument();
    expect((await screen.findAllByText('MISSING SOURCE')).length).toBeGreaterThan(0);
    expect(document.querySelector('[data-clip-id="clip:missing"]')).toBeInTheDocument();
  });

  it('shows the current load phase and keeps a stalled load pending until activation', async () => {
    const api = createFakeNativeApi();
    api.emitRuntimeProjectionStatus({
      ...api.runtimeProjection,
      state: 'preparing',
      loadProgress: {
        operationId: 1,
        stage: {
          phase: 'restoring',
          ownerId: '',
          deviceId: 'instrument-1',
          pluginPath: 'C:\\Plugins\\SampleTank 4.vst3',
          completedDevices: 13,
          totalDevices: 26,
        },
        elapsedMs: 120000,
        phaseElapsedMs: 40000,
        stalled: true,
      },
    });
    renderWorkspace(api);
    const wait = await screen.findByRole('status', { name: 'Loading instruments' });
    expect(wait).toHaveTextContent('13 / 26');
    expect(wait).toHaveTextContent('Restoring · SampleTank 4 · 120s');
    expect(wait).toHaveTextContent('SampleTank 4 is taking longer than usual.');
    expect(screen.queryByRole('button', { name: 'Retry' })).not.toBeInTheDocument();
    act(() =>
      api.emitRuntimeProjectionStatus({
        ...api.runtimeProjection,
        state: 'active',
        loadProgress: undefined,
      }),
    );
    await waitFor(() =>
      expect(screen.queryByRole('status', { name: 'Loading instruments' })).not.toBeInTheDocument(),
    );
  });

  it('reports a projection failure in place and recovers through the retry action', async () => {
    // Arrange: the projection fails and its retry notice is shown.
    const api = createFakeNativeApi();
    const failure = 'Audio preparation failed. Retry to prepare audio.';
    api.emitRuntimeProjectionStatus({
      ...api.runtimeProjection,
      state: 'failed',
      operationId: 1,
      activeProjectionSequence: null,
    });
    let resolveRetry!: (status: RuntimeProjectionStatus) => void;
    api.setResponse(
      'retryRuntimeProjection',
      new Promise<RuntimeProjectionStatus>((resolve) => {
        resolveRetry = resolve;
      }),
    );
    renderWorkspace(api);

    // Assert
    expect(await screen.findByText(failure)).toBeInTheDocument();

    // Act: Retry withdraws the failure while preparation runs again.
    fireEvent.click(screen.getByRole('button', { name: 'Retry' }));
    expect(api.calls).toContain('retryRuntimeProjection');
    await waitFor(() =>
      expect(screen.queryByRole('button', { name: 'Retry' })).not.toBeInTheDocument(),
    );

    // Assert: the failure no longer covers the Arrangement once preparation succeeds.
    act(() =>
      resolveRetry({
        ...api.runtimeProjection,
        state: 'active',
        operationId: 1,
        runningOperationId: null,
        activeProjectionSequence: 1,
        completedAtMs: 1,
      }),
    );
    await waitFor(() => expect(screen.queryByText(failure)).not.toBeInTheDocument());
  });

  it('does not send an Audio clip move to an Instrument Track', async () => {
    const session = defaultSession();
    session.arrangement.tracks.push(
      {
        externalAudioSourceTrackIds: [],
        panLaw: 'equalPower' as const,
        id: asTrackId('track:audio'),
        name: 'Audio',
        kind: 'audio',
        gainDb: 0,
        pan: 0,
        effects: [],
      },
      {
        externalAudioSourceTrackIds: [],
        panLaw: 'equalPower' as const,
        id: asTrackId('track:instrument'),
        name: 'Instrument',
        kind: 'instrument',
        gainDb: 0,
        pan: 0,
        effects: [],
      },
    );
    session.arrangement.audioClips.push({
      id: asClipId('clip:movable-audio'),
      name: 'Movable audio',
      trackId: asTrackId('track:audio'),
      assetId: asAssetId('asset:audio'),
      startTick: 0,
      sourceRange: { start: 0, end: 48_000 },
      sourceSampleRate: 48_000,
      timelineDuration: { frames: 48_000, sampleRate: 48_000 },
      gainDb: 0,
      pan: 0,
      fadeIn: { frames: 0, sampleRate: 48_000 },
      fadeOut: { frames: 0, sampleRate: 48_000 },
      loopEnabled: false,
      muted: false,
      fadeShape: 'equalPower',
      takeVariant: 'raw',
    });
    const api = createFakeNativeApi({ bootstrapState: { canonical: canonicalState(session) } });
    const { container } = renderWorkspace(api, { session });
    const clip = container.querySelector<HTMLElement>('[data-clip-id="clip:movable-audio"]')!;

    fireEvent.pointerDown(clip, { pointerId: 1, clientX: 0, clientY: 0 });
    fireEvent.pointerMove(clip, { pointerId: 1, clientX: 0, clientY: 0 });
    fireEvent.pointerUp(clip, { pointerId: 1, clientX: 0, clientY: 0 });

    await waitFor(() =>
      expect(screen.getByText('Audio clips go on audio tracks')).toBeInTheDocument(),
    );
    expect(api.calls).not.toContain('moveAudioClips');
  });

  it('preserves an off-grid clip tick when dragging it vertically to another track', async () => {
    const session = offGridAudioMoveSession();
    let movedClips: AudioClipMove[] = [];
    const api = createFakeNativeApi({ bootstrapState: { canonical: canonicalState(session) } });
    api.setResponse('moveAudioClips', (moves: AudioClipMove[]) => {
      movedClips = moves;
      return api.mutationResult(session);
    });
    const { container } = renderWorkspace(api, { session });
    const rows = [...container.querySelectorAll<HTMLElement>('[data-arrange-track]')];
    rows.forEach((row, index) => {
      vi.spyOn(row, 'getBoundingClientRect').mockReturnValue({
        top: index * 70,
        bottom: (index + 1) * 70,
      } as DOMRect);
    });
    const clip = container.querySelector<HTMLElement>('[data-clip-id="clip:off-grid"]')!;

    fireEvent.pointerDown(clip, { pointerId: 1, clientX: 100, clientY: 35 });
    fireEvent.pointerMove(clip, { pointerId: 1, clientX: 102, clientY: 85 });
    fireEvent.pointerMove(clip, { pointerId: 1, clientX: 107, clientY: 115 });
    fireEvent.pointerUp(clip, { pointerId: 1, clientX: 107, clientY: 115 });

    await waitFor(() => expect(api.calls).toContain('moveAudioClips'));
    expect(movedClips).toEqual([
      { clipId: 'clip:off-grid', startTick: 1_100, trackId: 'track:target' },
    ]);
  });

  it('recognizes a horizontal move after the clip has moved vertically', async () => {
    const session = offGridAudioMoveSession();
    let movedClips: AudioClipMove[] = [];
    const api = createFakeNativeApi({ bootstrapState: { canonical: canonicalState(session) } });
    api.setResponse('moveAudioClips', (moves: AudioClipMove[]) => {
      movedClips = moves;
      return api.mutationResult(session);
    });
    const { container } = renderWorkspace(api, { session });
    const rows = [...container.querySelectorAll<HTMLElement>('[data-arrange-track]')];
    rows.forEach((row, index) => {
      vi.spyOn(row, 'getBoundingClientRect').mockReturnValue({
        top: index * 70,
        bottom: (index + 1) * 70,
      } as DOMRect);
    });
    const clip = container.querySelector<HTMLElement>('[data-clip-id="clip:off-grid"]')!;

    fireEvent.pointerDown(clip, { pointerId: 1, clientX: 100, clientY: 35 });
    fireEvent.pointerMove(clip, { pointerId: 1, clientX: 102, clientY: 105 });
    fireEvent.pointerMove(clip, { pointerId: 1, clientX: 132, clientY: 105 });
    fireEvent.pointerUp(clip, { pointerId: 1, clientX: 132, clientY: 105 });

    await waitFor(() => expect(api.calls).toContain('moveAudioClips'));
    expect(movedClips).toHaveLength(1);
    expect(movedClips[0]).toMatchObject({
      clipId: 'clip:off-grid',
      trackId: 'track:target',
    });
    expect(movedClips[0]!.startTick).not.toBe(1_100);
  });

  it('adds a Track from the context menu on the empty area below the Tracks', async () => {
    // Arrange
    const session = defaultSession();
    session.arrangement.tracks.push({
      externalAudioSourceTrackIds: [],
      panLaw: 'equalPower' as const,
      id: asTrackId('track:instrument'),
      name: 'Instrument',
      kind: 'instrument',
      gainDb: 0,
      pan: 0,
      effects: [],
    });
    const api = createFakeNativeApi({ bootstrapState: { canonical: canonicalState(session) } });
    let addArgs: Parameters<FakeNativeApi['addTrack']> | undefined;
    api.addTrack = async (...args) => {
      addArgs = args;
      api.calls.push('addTrack');
      return api.mutationResult(session);
    };
    const { container } = renderWorkspace(api, { session });
    const timeline = container.querySelector('[data-arrange-timeline]')!;

    // Act
    fireEvent.contextMenu(timeline, { clientX: 300, clientY: 300 });
    fireEvent.click(screen.getByRole('menuitem', { name: 'Add Audio Track' }));

    // Assert: the first Audio Track is numbered independently of Instrument Tracks
    await waitFor(() => expect(addArgs).toBeDefined());
    expect(addArgs?.[0]).toBe('Audio 1');
    expect(addArgs?.[1]).toBe('audio');
  });

  it('updates the loop and punch ranges from the Arrange timeline', async () => {
    const session = defaultSession();
    const work = defaultWork();
    work.loopRange = { enabled: true, startTick: 0, endTick: 3840 };
    work.punchRange = { startTick: 0, endTick: 1920 };
    let loopUpdates = 0;
    const api = createFakeNativeApi({
      bootstrapState: { canonical: canonicalState(session, work) },
    });
    api.setResponse('updateTimelineLoopRange', (enabled: boolean) => {
      const canonical = structuredClone(work);
      loopUpdates += 1;
      canonical.loopRange = enabled
        ? {
            enabled,
            startTick: loopUpdates === 1 ? 960 : 0,
            endTick: loopUpdates === 1 ? 3840 : 2880,
          }
        : { enabled: false, startTick: 0, endTick: 0 };
      return api.mutationResult(session, {}, canonical);
    });
    const widenedPunch = structuredClone(work);
    widenedPunch.punchRange = { startTick: 0, endTick: 2880 };
    api.setResponse('updateTimelinePunchRange', () =>
      api.mutationResult(session, {}, widenedPunch),
    );
    renderWorkspace(api, { session, work });

    const startHandle = screen.getByRole('slider', { name: 'Loop start' });
    fireEvent.pointerDown(startHandle, { clientX: 0 });
    fireEvent.pointerMove(window, { clientX: 100 });
    fireEvent.pointerUp(window, { clientX: 100 });

    const loopRange = screen.getByText('LOOP').parentElement!;
    await waitFor(() => expect(loopRange).toHaveStyle({ left: '24px' }));

    const endHandle = screen.getByRole('slider', { name: 'Loop end' });
    fireEvent.pointerDown(endHandle, { clientX: 0 });
    fireEvent.pointerMove(window, { clientX: -100 });
    fireEvent.pointerUp(window, { clientX: -100 });

    await waitFor(() => expect(loopRange).toHaveStyle({ width: '72px' }));
    expect(api.calls.filter((call) => call === 'updateTimelineLoopRange')).toHaveLength(2);

    const ruler = screen.getByLabelText('Timeline ruler');
    fireEvent.contextMenu(ruler, { clientX: 200, clientY: 8, button: 2 });
    fireEvent.click(await screen.findByRole('menuitem', { name: 'Clear Loop' }));

    await waitFor(() => expect(screen.queryByText('LOOP')).not.toBeInTheDocument());

    const punchEnd = screen.getByRole('slider', { name: 'Punch end' });
    fireEvent.pointerDown(punchEnd, { clientX: 0 });
    fireEvent.pointerMove(window, { clientX: 100 });
    fireEvent.pointerUp(window, { clientX: 100 });

    await waitFor(() => expect(punchEnd.parentElement!).toHaveStyle({ width: '72px' }));
  });

  it('fits the timeline view to the time selection or to the clip extent', async () => {
    // Arrange
    const session = defaultSession();
    session.arrangement.midiClips.push(
      {
        instrumentControlEvents: [],
        id: asClipId('clip:fit-start'),
        name: 'Fit start',
        trackId: asTrackId('track:unused'),
        startTick: 0,
        durationTicks: 960,
        notes: [],
        events: [],
        muted: false,
        loopEnabled: false,
      },
      {
        instrumentControlEvents: [],
        id: asClipId('clip:fit-end'),
        name: 'Fit end',
        trackId: asTrackId('track:unused'),
        startTick: 2880,
        durationTicks: 960,
        notes: [],
        events: [],
        muted: false,
        loopEnabled: false,
      },
    );
    const api = createFakeNativeApi({ bootstrapState: { canonical: canonicalState(session) } });
    const { container } = renderWorkspace(api, { session });
    const scroller = container.querySelector('[class*="scroller"]') as HTMLElement;
    Object.defineProperty(scroller, 'clientWidth', { value: 1408, configurable: true });
    const ruler = screen.getByLabelText('Timeline ruler');
    Object.defineProperty(ruler, 'getBoundingClientRect', {
      value: () => ({ left: 0, width: 2400, top: 0, bottom: 30, right: 2400, height: 30 }),
    });
    const zoom = screen.getByRole('group', { name: 'Timeline zoom' });

    // Act: a time selection fits the selected range.
    fireEvent.pointerDown(ruler, { clientX: 96 });
    fireEvent.pointerMove(window, { clientX: 124 });
    fireEvent.pointerUp(window, { clientX: 124 });
    fireEvent.keyDown(window, { key: 'z' });

    // Assert: the short selection needs more than the 1600% maximum, so it clamps there.
    expect(zoom.textContent).toBe('1600%');

    // Act: the clip extent fits the whole arrangement.
    fireEvent.keyDown(window, { key: 'f' });

    // Assert: 0..3840 ticks fitted into the usable width.
    const usableWidth = 1408 - TRACK_HEADER_WIDTH - 32;
    expect(zoom.textContent).toBe(`${Math.round((usableWidth / 3840) * 40 * 100)}%`);
  });

  it('adds, renames, and removes a marker through the Arrange timeline', async () => {
    const initial = defaultSession();
    const added = defaultWork();
    added.markers.push({ id: 'marker:1', name: 'Marker 1', tick: 960 });
    const renamed = structuredClone(added);
    renamed.markers[0]!.name = 'Verse';
    const removed = structuredClone(renamed);
    removed.markers = [];
    const api = createFakeNativeApi({
      bootstrapState: { canonical: canonicalState(initial) },
      responses: {
        addMarker: () => api.mutationResult(initial, {}, added),
        updateMarker: () => api.mutationResult(initial, {}, renamed),
        removeMarker: () => api.mutationResult(initial, {}, removed),
      },
    });
    renderWorkspace(api);
    const ruler = screen.getByLabelText('Timeline ruler');
    Object.defineProperty(ruler, 'getBoundingClientRect', {
      value: () => ({ left: 0, width: 2_400, top: 0, bottom: 30, right: 2_400, height: 30 }),
    });

    fireEvent.pointerDown(ruler, { clientX: 96 });
    fireEvent.keyDown(window, { key: 'm' });
    expect(await screen.findByText('Marker 1')).toBeInTheDocument();

    fireEvent.doubleClick(screen.getByText('Marker 1').closest('[data-marker-id]')!);
    const nameInput = screen.getByLabelText('Name');
    nameInput.focus();
    fireEvent.change(nameInput, { target: { value: 'Verse' } });
    fireEvent.keyDown(nameInput, { key: 'm' });
    expect(api.calls.filter((call) => call === 'addMarker')).toHaveLength(1);
    fireEvent.click(screen.getByRole('button', { name: 'Save' }));
    expect(await screen.findByText('Verse')).toBeInTheDocument();

    fireEvent.contextMenu(screen.getByText('Verse').closest('[data-marker-id]')!, {
      clientX: 40,
      clientY: 12,
    });
    fireEvent.click(await screen.findByRole('menuitem', { name: 'Delete' }));

    await waitFor(() => expect(api.calls).toContain('removeMarker'));
    await waitFor(() => expect(screen.queryByText('Verse')).not.toBeInTheDocument());
  });

  it('renders a change highlight band on the target track lane or ruler when a History group is selected', async () => {
    // Arrange
    const session = defaultSession();
    session.arrangement.tracks.push(mergeTrack('track:bass', 'instrument'));
    const entries = [
      { number: 1, createdAtMs: 1000, origin: 'person' as const, action: 'edit' },
      { number: 2, createdAtMs: 2000, origin: 'agent' as const, action: 'edit' },
    ];
    const api = createFakeNativeApi({
      bootstrapState: {
        canonical: canonicalState(session, undefined, defaultHistory({ head: entries[1] })),
      },
    });
    api.setResponse('listHistory', { entries, head: 2, scoreBase: null });
    api.setResponse('diffHistory', {
      from: entries[0],
      to: entries[1],
      ppq: 960,
      changes: [],
      groups: [
        {
          trackId: 'track:bass',
          range: { startTick: 3840, endTick: 7680 },
          changes: [],
          notesAdded: 1,
          notesRemoved: 0,
          notesModified: 0,
        },
        {
          trackId: null,
          range: { startTick: 0, endTick: 3840 },
          changes: [],
          notesAdded: 0,
          notesRemoved: 0,
          notesModified: 0,
        },
      ],
    });
    const { container, session: testSession } = renderWorkspace(api, { session });
    await loadHistory(testSession);
    act(() => {
      testSession.actions.workspace.toggleLowerView('history');
      testSession.actions.history.selectGroup(0);
    });

    // Assert: track group highlights only that track's lane
    await waitFor(() =>
      expect(
        container.querySelector('[data-track-id="track:bass"] [data-change-highlight="lane"]'),
      ).toBeInTheDocument(),
    );
    expect(container.querySelector('[data-change-highlight="ruler"]')).not.toBeInTheDocument();

    // Act & Assert: song-level group highlights the ruler instead
    act(() => testSession.actions.history.selectGroup(1));
    expect(container.querySelector('[data-change-highlight="ruler"]')).toBeInTheDocument();
    expect(container.querySelector('[data-change-highlight="lane"]')).not.toBeInTheDocument();

    // Act & Assert: deselect clears highlight
    act(() => testSession.actions.history.selectGroup(null));
    expect(container.querySelector('[data-change-highlight]')).not.toBeInTheDocument();
  });
});
