import { asTrackId, asDeviceId, asSendId } from '@/model/ids';
// @vitest-environment jsdom
import type { MixBus } from '@/model/generated';
import { DEFAULT_BUS_WORK } from '@/model/work';
import { defaultSession, defaultWork } from '@/native/preview/fixtures';
import { createFakeNativeApi, fakeAudioStatus } from '@/test/support/fake-native-api';
import {
  createTestSession,
  renderWithSession,
  TestSessionProvider,
} from '@/test/support/session-provider';
import '@testing-library/jest-dom/vitest';
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, expect, it, vi } from 'vitest';
import { MixerPanel } from '@/features/mixer/MixerPanel';
import { ToastStack } from '@/shared/ui/message/ToastStack';

afterEach(cleanup);

it('edits Group and Send routes, commits their controls, and opens Bus and Master Devices', async () => {
  const session = defaultSession();
  session.arrangement.tracks.push({
    id: asTrackId('track:1'),
    name: 'Keys',
    kind: 'instrument',
    gainDb: 0,
    pan: 0,
    externalAudioSourceTrackIds: [],
    panLaw: 'equalPower',
    instrument: {
      id: asDeviceId('inst:1'),
      name: 'MODO BASS 2',
      bypassed: false,
      midi: { transposeSemitones: 0, playableNotes: null, keyswitches: [] },
      source: {
        type: 'vst3',
        path: 'modo-bass.vst3',
        parameterValues: [],
        disabledPlaceholder: false,
      },
    },
    effects: [
      {
        id: asDeviceId('fx:1'),
        name: 'Pro-Q 3',
        bypassed: false,
        source: {
          type: 'vst3',
          path: 'pro-q.vst3',
          parameterValues: [],
          disabledPlaceholder: false,
        },
      },
    ],
  });
  const api = createFakeNativeApi();
  api.openPluginEditor = vi.fn().mockResolvedValue(undefined);
  const work = defaultWork();
  const receipt = () => api.mutationResult(structuredClone(session), {}, structuredClone(work));
  api.addMixBus = vi.fn(async (name, kind) => {
    session.arrangement.mixer.buses.push({
      id: `bus:${kind}`,
      name,
      kind,
      gainDb: 0,
      pan: 0,
      panLaw: 'equalPower',
      effects: [],
    });
    return receipt();
  });
  api.setTrackOutput = vi.fn(async (_, busId) => {
    session.arrangement.tracks[0]!.outputBusId = busId ?? undefined;
    return receipt();
  });
  api.addSend = vi.fn(async (trackId, returnBusId, levelDb, position) => {
    session.arrangement.mixer.sends.push({
      id: asSendId('send:1'),
      trackId,
      returnBusId,
      levelDb,
      position,
      enabled: true,
    });
    return receipt();
  });
  api.updateSend = vi.fn(async (id, patch) => {
    if (patch.levelDb === -9) throw new Error('send rejected');
    Object.assign(
      session.arrangement.mixer.sends.find((send) => send.id === id)!,
      patch,
    );
    return receipt();
  });
  api.updateMixBus = vi.fn(async (id, { muted, solo, ...patch }) => {
    Object.assign(
      session.arrangement.mixer.buses.find((bus) => bus.id === id)!,
      patch,
    );
    work.buses[id] = {
      ...DEFAULT_BUS_WORK,
      ...work.buses[id],
      ...(typeof muted === 'boolean' && { muted }),
      ...(typeof solo === 'boolean' && { solo }),
    };
    return receipt();
  });
  api.removeMixBus = vi.fn(async (id) => {
    session.arrangement.mixer.buses = session.arrangement.mixer.buses.filter(
      (bus) => bus.id !== id,
    );
    return receipt();
  });
  api.previewChannelMix = vi.fn().mockResolvedValue(undefined);
  api.previewSendLevel = vi.fn().mockResolvedValue(undefined);
  // The testSession owns its snapshot; the stubs mutate the test's copy so accepted canonicals differ.
  const testSession = createTestSession(api, { session: structuredClone(session) });
  render(
    <TestSessionProvider api={api} session={testSession}>
      <MixerPanel onOpenMixdown={() => undefined} />
      <ToastStack />
    </TestSessionProvider>,
  );
  expect(screen.getByLabelText('Keys gain')).toHaveStyle('--fill-direction: to top');
  expect(screen.getByLabelText('Keys pan')).toHaveStyle('--fill-direction: to right');
  expect(screen.getByLabelText('Master mixer gain')).toHaveStyle('--fill-direction: to top');
  fireEvent.click(screen.getByRole('button', { name: 'MODO BASS 2' }));
  expect(api.openPluginEditor).toHaveBeenCalledWith({ kind: 'track', id: 'track:1' }, 'inst:1');
  fireEvent.click(screen.getByRole('button', { name: 'Pro-Q 3' }));
  expect(api.openPluginEditor).toHaveBeenCalledWith({ kind: 'track', id: 'track:1' }, 'fx:1');
  expect(testSession.store.getState().view.workspace.lower.view).toBe('closed');
  const add = async (kind: MixBus['kind'], expectedName: string) => {
    fireEvent.click(screen.getByRole('button', { name: kind === 'group' ? 'Group' : 'Return' }));
    await screen.findByRole('article', { name: `${expectedName} mixer channel` });
  };
  await add('group', 'Group 1');
  expect(screen.getByLabelText('Group 1 gain')).toHaveStyle('--fill-direction: to top');
  await add('return', 'Return 1');
  fireEvent.click(screen.getByRole('button', { name: 'Master' }));
  fireEvent.change(screen.getByLabelText('Main output'), { target: { value: 'bus:group' } });
  await waitFor(() => expect(screen.getByLabelText('Main output')).toHaveValue('bus:group'));
  fireEvent.change(screen.getByLabelText('Add Send'), { target: { value: 'bus:return' } });
  const send = await screen.findByRole('group', { name: 'Return 1 send' });
  const slider = within(send).getByLabelText('Return 1 send level');
  fireEvent.click(within(send).getByRole('button', { name: 'Automation' }));
  expect(
    testSession.store.getState().view.workspace.automation.trackTargets[asTrackId('track:1')],
  ).toEqual({
    kind: 'sendLevel',
    sendId: 'send:1',
  });
  fireEvent.pointerDown(slider);
  fireEvent.change(slider, { target: { value: '-12' } });
  fireEvent.pointerUp(slider);
  fireEvent.blur(slider);
  await waitFor(() => expect(session.arrangement.mixer.sends[0]!.levelDb).toBe(-12));
  expect(api.updateSend).toHaveBeenCalledTimes(1);
  expect(api.previewSendLevel).toHaveBeenCalledWith('send:1', -12);
  fireEvent.pointerDown(slider);
  fireEvent.change(slider, { target: { value: '-9' } });
  fireEvent.pointerUp(slider);
  expect(await screen.findByText('send rejected')).toBeInTheDocument();
  const routingDialog = screen.getByRole('dialog', { name: 'Keys routing' });
  const errorText = screen.getByText('send rejected');
  const notification = errorText.closest('[role="alert"]');
  expect(notification).toContainElement(errorText);
  expect(routingDialog).not.toContainElement(errorText);
  expect(session.arrangement.mixer.sends[0]!.levelDb).toBe(-12);
  const enabled = within(send).getByRole('switch', { name: 'Enabled' });
  fireEvent.click(enabled);
  await waitFor(() => expect(session.arrangement.mixer.sends[0]!.enabled).toBe(false));
  expect(api.updateSend).toHaveBeenCalledWith('send:1', { enabled: false });
  expect(slider).toBeDisabled();
  fireEvent.click(enabled);
  await waitFor(() => expect(session.arrangement.mixer.sends[0]!.enabled).toBe(true));
  expect(api.updateSend).toHaveBeenCalledWith('send:1', { enabled: true });
  expect(session.arrangement.mixer.sends[0]!.levelDb).toBe(-12);
  fireEvent.click(within(send).getByRole('button', { name: 'Pre' }));
  await waitFor(() =>
    expect(within(send).getByRole('button', { name: 'Pre' })).toHaveAttribute(
      'aria-pressed',
      'true',
    ),
  );
  fireEvent.click(screen.getByRole('button', { name: 'Close' }));
  expect(await screen.findByRole('button', { name: 'Group 1 · 1' })).toBeInTheDocument();
  const group = screen.getByRole('article', { name: 'Group 1 mixer channel' });
  fireEvent.click(within(group).getByRole('button', { name: 'Automation' }));
  expect(testSession.store.getState().view.workspace.automation.mixerTarget).toEqual({
    kind: 'busMix',
    busId: 'bus:group',
    parameter: 'gain',
  });
  const gain = within(group).getByLabelText('Group 1 gain');
  fireEvent.pointerDown(gain);
  fireEvent.change(gain, { target: { value: '-9' } });
  fireEvent.pointerUp(gain);
  fireEvent.blur(gain);
  await waitFor(() => expect(session.arrangement.mixer.buses[0]!.gainDb).toBe(-9));
  fireEvent.click(within(group).getByRole('button', { name: 'Group 1 mute' }));
  await waitFor(() =>
    expect(within(group).getByRole('button', { name: 'Group 1 mute' })).toHaveAttribute(
      'aria-pressed',
      'true',
    ),
  );
  fireEvent.click(within(group).getByRole('button', { name: 'Add FX' }));
  expect(testSession.store.getState().view.workspace.selection).toEqual({
    kind: 'bus',
    busId: 'bus:group',
  });
  expect(testSession.store.getState().view.workspace.lower.view).toBe('devices');
  fireEvent.click(
    within(screen.getByRole('complementary', { name: 'Master mixer channel' })).getByRole(
      'button',
      { name: 'Add FX' },
    ),
  );
  expect(testSession.store.getState().view.workspace.selection).toEqual({ kind: 'master' });
  fireEvent.click(
    within(screen.getByRole('complementary', { name: 'Master mixer channel' })).getByRole(
      'button',
      { name: 'Automation' },
    ),
  );
  expect(testSession.store.getState().view.workspace.automation.mixerTarget).toEqual({
    kind: 'masterGain',
  });
});

it('shows on the Master that an output overload mutes the output', () => {
  const api = createFakeNativeApi({
    audio: fakeAudioStatus({ state: 'muted', muteReasons: 16 }),
  });

  renderWithSession(<MixerPanel onOpenMixdown={() => undefined} />, { api });

  expect(
    within(screen.getByRole('complementary', { name: 'Master mixer channel' })).getByText(
      'OVERLOAD',
    ),
  ).toBeInTheDocument();
});
