// @vitest-environment jsdom
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import type { AudioStatus, RuntimeProjectionStatus } from '@/model/generated';
import { selectBoot } from '@/session/mirror/selectors';
import { bindSessionRuntime } from '@/session/runtime';
import { bindWorkstationStartup } from '@/session/workstation-startup';
import { createFakeNativeApi } from '@/test/support/fake-native-api';
import { createTestSession } from '@/test/support/session-provider';

let unbind: (() => void) | undefined;
beforeEach(() => vi.useFakeTimers());
afterEach(() => {
  unbind?.();
  unbind = undefined;
  vi.useRealTimers();
});

function setup() {
  const api = createFakeNativeApi({ bootstrapState: { nativeAvailable: false } });
  const session = createTestSession(api);
  const mirror = () => session.store.getState().mirror;
  return { api, session, mirror };
}

it('probes audio devices with the Host initial load', async () => {
  const { api, session } = setup();
  const probes: unknown[][] = [];
  api.setResponse('probeAudioDevices', (...arguments_: unknown[]) => {
    probes.push(arguments_);
    return { drivers: [], refreshedAtMs: 1, message: 'fake' };
  });
  unbind = bindSessionRuntime(session);

  await vi.advanceTimersByTimeAsync(200);

  expect(probes).toEqual([[false]]);
});

it('loads recordings and computer-only startup work while leaving rig loading to workstation startup', async () => {
  // Arrange
  const computer = createFakeNativeApi({
    bootstrapState: { runtimeStartupFinished: false, safeMode: false },
  });
  const computerSession = createTestSession(computer);
  const stopComputer = bindSessionRuntime(computerSession);
  const browser = createFakeNativeApi({ atComputer: false });
  const browserSession = createTestSession(browser);
  const stopBrowser = bindSessionRuntime(browserSession);
  unbind = () => {
    stopComputer();
    stopBrowser();
  };

  // Act
  await vi.advanceTimersByTimeAsync(200);

  // Assert
  expect(computer.calls).toEqual(expect.arrayContaining(['getAudioStatus', 'listRecordings']));
  expect(computer.calls.filter((name) => name === 'enableMidiListening')).toHaveLength(1);
  expect(computer.calls.filter((name) => name === 'probeAudioDevices')).toHaveLength(1);
  expect(computer.calls).not.toContain('startScanJob');
  expect(computer.calls).not.toContain('getRigState');
  expect(browser.calls).toContain('listRecordings');
  expect(browser.calls).not.toContain('enableMidiListening');
  expect(browser.calls).not.toContain('probeAudioDevices');
});

it('runs the playhead clock only during playback and stops it on pause or disposal', async () => {
  const { api, session } = setup();
  const { transport } = session.actions;
  unbind = bindSessionRuntime(session);
  await vi.advanceTimersByTimeAsync(0);
  const advance = vi.spyOn(transport, 'advance');
  await vi.advanceTimersByTimeAsync(1000);
  expect(advance).not.toHaveBeenCalled();

  api.emitTransportStatus({ state: 'playing', timelineTick: 480 });
  await vi.advanceTimersByTimeAsync(64);
  expect(advance).toHaveBeenCalled();
  expect(transport.playhead.current).toBeGreaterThan(480);
  api.emitTransportStatus({ state: 'paused', timelineTick: 720 });
  const calls = advance.mock.calls.length;
  await vi.advanceTimersByTimeAsync(500);
  expect(advance).toHaveBeenCalledTimes(calls);
  expect(transport.playhead.current).toBe(720);

  api.emitTransportStatus({ state: 'playing' });
  unbind();
  unbind = undefined;
  await vi.advanceTimersByTimeAsync(64);
  expect(advance).toHaveBeenCalledTimes(calls);
});

it('finishes every read of a playback frame before the first write and survives a failing view', async () => {
  // Arrange
  const { api, session } = setup();
  const reportError = vi.fn();
  vi.stubGlobal('reportError', reportError);
  unbind = bindSessionRuntime(session);
  await vi.advanceTimersByTimeAsync(0);
  const steps: string[] = [];
  const failure = new Error('view failed');
  const view = (name: string) => () => {
    steps.push(`read ${name}`);
    return () => {
      steps.push(`write ${name}`);
    };
  };
  session.playbackFrames.subscribe(view('a'));
  session.playbackFrames.subscribe(() => {
    throw failure;
  });
  const unsubscribe = session.playbackFrames.subscribe(view('b'));

  // Act
  api.emitTransportStatus({ state: 'playing' });
  vi.advanceTimersToNextFrame();
  unsubscribe();
  vi.advanceTimersToNextFrame();
  vi.unstubAllGlobals();

  // Assert
  expect(steps).toEqual(['read a', 'read b', 'write a', 'write b', 'read a', 'write a']);
  expect(reportError).toHaveBeenCalledWith(failure);
});

it('rejects old Project reads when the active Project changes', async () => {
  const { api, session, mirror } = setup();
  let resolveAudio!: (status: AudioStatus) => void;
  let resolveProjection!: (status: RuntimeProjectionStatus) => void;
  const audio = new Promise<AudioStatus>((resolve) => {
    resolveAudio = resolve;
  });
  const projection = new Promise<RuntimeProjectionStatus>((resolve) => {
    resolveProjection = resolve;
  });
  const currentAudio = { ...api.audio, timelineTick: 2000 };
  const currentProjection = { ...api.runtimeProjection, operationId: 10 };
  let audioReads = 0;
  let projectionReads = 0;
  api.setResponse('getAudioStatus', () => (++audioReads === 1 ? audio : currentAudio));
  api.setResponse('getRuntimeProjectionStatus', () =>
    ++projectionReads === 1 ? projection : currentProjection,
  );
  unbind = bindSessionRuntime(session);
  await vi.advanceTimersByTimeAsync(0);

  const boot = selectBoot(mirror())!;
  session.store.dispatchHostEvent({
    type: 'projectActivated',
    activation: {
      canonical: { ...boot.canonical, projectId: 'another', sequence: boot.canonical.sequence + 1 },
      projectState: { ...boot.projectState, activeProjectId: 'another' },
      recovered: boot.recovered,
    },
  });
  await vi.advanceTimersByTimeAsync(0);
  resolveAudio({ ...api.audio, timelineTick: 960 });
  resolveProjection({ ...api.runtimeProjection, operationId: 99 });
  await vi.advanceTimersByTimeAsync(100);

  expect(session.actions.transport.playhead.current).toBe(2000);
  expect(mirror().runtimeProjection.operationId).toBe(10);
});

it('keeps a local seek and newer audio events when initial reads finish late', async () => {
  const { api, session, mirror } = setup();
  let resolvePosition!: (status: AudioStatus) => void;
  let resolveInitialAudio!: (status: AudioStatus) => void;
  const position = new Promise<AudioStatus>((resolve) => {
    resolvePosition = resolve;
  });
  const initialAudio = new Promise<AudioStatus>((resolve) => {
    resolveInitialAudio = resolve;
  });
  let reads = 0;
  api.setResponse('getAudioStatus', () => (++reads === 1 ? position : initialAudio));
  unbind = bindSessionRuntime(session);
  await vi.advanceTimersByTimeAsync(0);

  session.actions.transport.seekLocally(960);
  resolvePosition({ ...api.audio, timelineTick: 480 });
  await vi.advanceTimersByTimeAsync(150);
  expect(session.actions.transport.playhead.current).toBe(960);
  api.emitAudioStatus({ ...api.audio, message: 'new event' });
  resolveInitialAudio({ ...api.audio, message: 'old read' });
  await vi.advanceTimersByTimeAsync(100);

  expect(mirror().audioStatus.message).toBe('new event');
});

it('reloads the initial Host state after reconnecting on the same Host', async () => {
  // Arrange
  const { api, session } = setup();
  const enableMidi = vi.spyOn(api, 'enableMidiListening');
  let audioReads = 0;
  api.setResponse('getAudioStatus', () => {
    audioReads += 1;
    return api.audio;
  });
  const stopSession = bindSessionRuntime(session);
  const stopWorkstation = bindWorkstationStartup(session);
  unbind = () => {
    stopSession();
    stopWorkstation();
  };
  await vi.advanceTimersByTimeAsync(200);
  expect(enableMidi).toHaveBeenCalledTimes(1);
  const initialReads = audioReads;

  // Act: the same Host becomes ready again
  session.store.dispatchHostEvent({ type: 'hostReconnectingChanged', reconnecting: true });
  await vi.advanceTimersByTimeAsync(0);
  session.store.dispatchHostEvent({ type: 'hostReconnectingChanged', reconnecting: false });
  await vi.advanceTimersByTimeAsync(200);

  // Assert
  expect(enableMidi).toHaveBeenCalledTimes(2);
  expect(audioReads).toBeGreaterThan(initialReads);
});

it('mirrors the audition the Host reports', () => {
  // Arrange
  const { api, session, mirror } = setup();
  unbind = bindSessionRuntime(session);
  const status = { state: 'live' as const, revision: 4, range: { startTick: 0, endTick: 3840 } };

  // Act
  api.emitAuditionStatus(status);

  // Assert
  expect(mirror().audition).toEqual(status);
});
