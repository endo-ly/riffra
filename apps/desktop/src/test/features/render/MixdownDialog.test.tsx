import { createTestSession, TestSessionProvider } from '@/test/support/session-provider';
// @vitest-environment jsdom
import type { MixdownSettings, RenderResult, RenderSettingsPatch } from '@/model/generated';
import { canonicalState, defaultSession, defaultWork } from '@/native/preview/fixtures';
import { asAssetId } from '@/model/ids';
import { NativeCommandError } from '@/native/invoke';
import { createFakeNativeApi } from '@/test/support/fake-native-api';
import '@testing-library/jest-dom/vitest';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { useState } from 'react';
import { afterEach, expect, it, vi } from 'vitest';
import { MixdownDialog } from '@/features/render/MixdownDialog';

afterEach(cleanup);

it('starts an unchanged mixdown render without committing a settings mutation', async () => {
  const session = defaultSession();
  const api = createFakeNativeApi();
  const setRenderSettings = vi.fn(async () => {
    throw new Error('unchanged settings must not be committed');
  });
  api.setRenderSettings = setRenderSettings;
  const startRenderJob = vi.fn(async () => ({
    kind: 'render' as const,
    id: 'job:render',
    state: 'running' as const,
    progress: 0,
    message: 'rendering',
    result: null,
  }));
  api.startRenderJob = startRenderJob;
  render(
    <TestSessionProvider api={api}>
      <MixdownDialog session={session} work={defaultWork()} onClose={() => undefined} />
    </TestSessionProvider>,
  );

  fireEvent.click(screen.getByRole('button', { name: 'Save and render' }));

  await waitFor(() => expect(startRenderJob).toHaveBeenCalledOnce());
  expect(setRenderSettings).not.toHaveBeenCalled();
});

it.each(['measured', 'unavailable'] as const)(
  'saves canonical loudness targets and displays the completed %s WAV',
  async (state) => {
    const session = defaultSession();
    const work = defaultWork();
    const api = createFakeNativeApi();
    const setRenderSettings = vi.fn(async (patch: RenderSettingsPatch) => {
      const { tailSeconds, ...mixdown } = patch;
      session.settings.mixdown = structuredClone(mixdown as MixdownSettings);
      work.render.tailSeconds = tailSeconds ?? work.render.tailSeconds;
      return {
        canonical: canonicalState(structuredClone(session), structuredClone(work)),
        createdEntityIds: {},
        projection: { state: 'notRequired' as const },
      };
    });
    api.setRenderSettings = setRenderSettings;
    const result: RenderResult = {
      renderId: 'render-1',
      mastering:
        state === 'measured'
          ? {
              target: { integratedLufs: -16, truePeakDb: -2, loudnessRangeLu: 11 },
              deviation: { integratedLufs: -0.12, truePeakDb: -0.08, loudnessRangeLu: -7 },
            }
          : null,
      measurements: {
        sections: [],
        scoreSections: [],
        sectionLoudnessState:
          state === 'measured'
            ? { state: 'measured' }
            : { state: 'unavailable', reason: 'section log is invalid' },
        samplePeakDbfs: state === 'measured' ? -3.01 : 1.94,
        loudness:
          state === 'measured'
            ? {
                state,
                measurement: { integratedLufs: -16.12, truePeakDb: -2.08, loudnessRangeLu: 4 },
              }
            : { state, reason: 'loudness meter could not be initialized' },
      },
      warnings: state === 'measured' ? [] : ['sample peak exceeds 0 dbfs'],
      assetId: asAssetId('asset:output'),
      projectId: null,
      sourceRevision: null,
      createdAtMs: null,
      path: 'C:/renders/final.wav',
      exportedPath: null,
      sampleRate: 48000,
      frames: 192000,
      durationMs: 4000,
      clipCount: 1,
      rangeStartMs: 0,
      rangeEndMs: 4000,
      normalized: false,
      rangeKind: 'entireArrangement',
      trackId: null,
      sectionName: null,
      sectionOccurrence: null,
      preRollSeconds: 0,
      pacing: {
        renderMode: 'offline',
        pluginWarmUpSeconds: 0,
        realtimePlugins: [],
        cachedInstruments: [],
      },
      state: 'completed',
      message: 'completed',
    };
    const startRenderJob = vi.fn(async () => ({
      kind: 'render' as const,
      id: 'job:render',
      state: 'completed' as const,
      progress: 1,
      message: 'completed',
      result,
    }));
    api.startRenderJob = startRenderJob;
    function Harness() {
      const [current, setCurrent] = useState(structuredClone(session));
      const [currentWork, setCurrentWork] = useState(structuredClone(work));
      const [testSession] = useState(() =>
        createTestSession(api, {
          applyCanonical: (canonical) => {
            setCurrent(canonical.session);
            setCurrentWork(canonical.work);
          },
        }),
      );
      return (
        <TestSessionProvider api={api} session={testSession}>
          <MixdownDialog session={current} work={currentWork} onClose={() => undefined} />
        </TestSessionProvider>
      );
    }
    render(<Harness />);
    fireEvent.change(screen.getByLabelText('Tail (seconds)'), { target: { value: '3' } });
    if (state === 'measured') {
      fireEvent.click(screen.getByLabelText('Loudness Target'));
      fireEvent.change(screen.getByLabelText('Target Integrated LUFS'), {
        target: { value: '-16' },
      });
      fireEvent.change(screen.getByLabelText('True Peak ceiling (dBTP)'), {
        target: { value: '-2' },
      });
    }
    fireEvent.click(screen.getByRole('button', { name: 'Save and render' }));
    await waitFor(() => expect(work.render.tailSeconds).toBe(3));
    if (state === 'measured') {
      expect(session.settings.mixdown.mastering?.integratedLufs).toBe(-16);
      expect(session.settings.mixdown.mastering?.truePeakDb).toBe(-2);
    } else expect(session.settings.mixdown.mastering).toBeNull();
    await screen.findByText('C:/renders/final.wav');
    expect(setRenderSettings).toHaveBeenCalledOnce();
    expect(startRenderJob).toHaveBeenCalledOnce();
    expect(setRenderSettings.mock.invocationCallOrder[0]).toBeLessThan(
      startRenderJob.mock.invocationCallOrder[0]!,
    );
    if (state === 'measured') {
      expect(screen.getByText('-16.12 LUFS')).toBeInTheDocument();
      expect(screen.getByText('-2.08 dBTP')).toBeInTheDocument();
      expect(screen.getByText('4.00 LU')).toBeInTheDocument();
      expect(screen.getByText('-3.01 dBFS')).toBeInTheDocument();
      expect(screen.getByText(/^Target -16 LUFS/)).toHaveTextContent('Completed -16.12 LUFS');
    } else {
      expect(screen.getByText('loudness meter could not be initialized')).toBeInTheDocument();
      expect(screen.getByText('section log is invalid')).toBeInTheDocument();
      expect(screen.getByText('1.94 dBFS')).toBeInTheDocument();
      expect(screen.getByText(/sample peak exceeds 0 dbfs/)).toBeInTheDocument();
    }
  },
);

it('releases local dirty state when the form returns to canonical values', () => {
  const session = defaultSession();
  const work = defaultWork();
  const api = createFakeNativeApi();
  function Harness() {
    const [currentWork, setCurrentWork] = useState(structuredClone(work));
    return (
      <TestSessionProvider api={api}>
        <MixdownDialog session={session} work={currentWork} onClose={() => undefined} />
        <button
          type="button"
          onClick={() =>
            setCurrentWork((current) => ({
              ...current,
              render: { ...current.render, tailSeconds: 5 },
            }))
          }
        >
          External tail update
        </button>
      </TestSessionProvider>
    );
  }
  render(<Harness />);
  const tail = screen.getByLabelText('Tail (seconds)');
  fireEvent.change(tail, { target: { value: '3' } });
  fireEvent.change(tail, { target: { value: '0' } });

  fireEvent.click(screen.getByRole('button', { name: 'External tail update' }));

  expect(screen.getByLabelText('Tail (seconds)')).toHaveValue(5);
});

it('offers the current song when the Score file could not be reflected', async () => {
  const api = createFakeNativeApi();
  const startRenderJob = vi
    .fn()
    .mockRejectedValueOnce(
      new NativeCommandError({
        code: 'commandFailed',
        message: 'the linked Score file is not reflected',
        details: {
          reason: 'scoreNotReflected',
          diagnostics: [
            {
              severity: 'error',
              path: 'phrases.theme',
              message: 'unknown degree',
              line: 12,
              column: 3,
            },
          ],
        },
      }),
    )
    .mockResolvedValue({
      kind: 'render',
      id: 'job:render',
      state: 'running',
      progress: 0,
      message: 'rendering',
      result: null,
    });
  api.startRenderJob = startRenderJob;
  render(
    <TestSessionProvider api={api}>
      <MixdownDialog session={defaultSession()} work={defaultWork()} onClose={() => undefined} />
    </TestSessionProvider>,
  );

  fireEvent.click(screen.getByRole('button', { name: 'Save and render' }));
  const alert = await screen.findByRole('alert');
  expect(alert).toHaveTextContent('phrases.theme:12:3 unknown degree');
  await waitFor(() =>
    expect(screen.getByRole('button', { name: 'Render the current song' })).toBeEnabled(),
  );
  fireEvent.click(screen.getByRole('button', { name: 'Render the current song' }));

  await waitFor(() => expect(startRenderJob).toHaveBeenCalledTimes(2));
  expect(startRenderJob.mock.calls.map((call) => call[1])).toEqual([false, true]);
  await waitFor(() => expect(screen.queryByRole('alert')).not.toBeInTheDocument());
});

it('does not report a user-cancelled render as an error', async () => {
  const session = defaultSession();
  const work = defaultWork();
  const api = createFakeNativeApi();
  api.startRenderJob = vi.fn(async () => ({
    kind: 'render' as const,
    id: 'job:cancel',
    state: 'running' as const,
    progress: 0,
    message: 'rendering',
    result: null,
  }));
  const testSession = createTestSession(api);
  api.cancelBackgroundJob = vi.fn(async () => {
    const status = {
      kind: 'render' as const,
      id: 'job:cancel',
      state: 'cancelled' as const,
      progress: 0,
      message: 'Cancelled by user',
      result: null,
    };
    testSession.store.dispatchHostEvent({ type: 'jobStatusChanged', status });
    return status;
  });
  render(
    <TestSessionProvider api={api} session={testSession}>
      <MixdownDialog session={session} work={work} onClose={() => undefined} />
    </TestSessionProvider>,
  );

  fireEvent.click(screen.getByRole('button', { name: 'Save and render' }));
  const cancel = await screen.findByRole('button', { name: 'Cancel render' });
  fireEvent.click(cancel);

  await waitFor(() =>
    expect(screen.getByRole('button', { name: 'Save settings' })).toBeInTheDocument(),
  );
  expect(screen.queryByRole('alert')).not.toBeInTheDocument();
});
