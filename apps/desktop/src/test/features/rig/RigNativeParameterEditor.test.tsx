import { asDeviceId } from '@/model/ids';
// @vitest-environment jsdom

import '@testing-library/jest-dom/vitest';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { EffectDevice, Rig } from '@/model/generated';
import { canonicalState, defaultSession, defaultWork } from '@/native/preview/fixtures';
import { RigNativeParameterEditor } from '@/features/rig/RigNativeParameterEditor';
import { createFakeNativeApi, type FakeNativeApi } from '@/test/support/fake-native-api';
import { createTestSession, TestSessionProvider } from '@/test/support/session-provider';

afterEach(cleanup);

const effect: EffectDevice = {
  id: asDeviceId('effect:rig-comp'),
  name: 'Compressor',
  bypassed: false,
  source: {
    type: 'internal',
    effectType: { kind: 'compressor', mode: 'clean' },
    params: { output_db: 0 },
  },
};
const rig: Rig = {
  id: 'rig:1',
  name: 'Live Rig',
  audioInput: { channelIndex: 0 },
  effects: [effect],
  gainDb: 0,
};

function renderRigEditor() {
  const rigState = { rigs: [rig], activeRigId: null, lastPlayedRigId: null };
  const api: FakeNativeApi = createFakeNativeApi({
    bootstrapState: { canonical: canonicalState(defaultSession(), defaultWork()) },
    rigState,
  });
  api.listRigEffectParameters = vi.fn(async () => [
    {
      index: 0,
      parameterId: 'output_db',
      name: 'Output',
      value: 0.5,
      defaultValue: 0.5,
      displayValue: '0.0 dB',
      label: 'dB',
      automatable: true,
      discrete: false,
      stepCount: 0,
      choices: [],
      nativeValue: 0,
      unit: 'db' as const,
      min: -24,
      max: 24,
    },
  ]);
  api.setRigNativeEffectParams = vi.fn(async (_rigId, _deviceId, params, effectType) => ({
    rigs: [
      {
        ...rig,
        effects: [
          {
            ...effect,
            source:
              effect.source.type === 'internal'
                ? {
                    ...effect.source,
                    effectType: effectType ?? effect.source.effectType,
                    params: { ...effect.source.params, ...params },
                  }
                : effect.source,
          },
        ],
      },
    ],
    activeRigId: null,
    lastPlayedRigId: null,
  }));
  const testSession = createTestSession(api, {
    session: defaultSession(),
    work: defaultWork(),
  });
  testSession.store.dispatchHostEvent({ type: 'rigStateChanged', state: rigState });
  render(
    <TestSessionProvider api={api} session={testSession}>
      <RigNativeParameterEditor rigId={rig.id} effect={effect} />
    </TestSessionProvider>,
  );
  return { api, session: testSession };
}

describe('RigNativeParameterEditor', () => {
  it('commits a slider drag once on release, not while dragging', async () => {
    // Arrange
    const { api } = renderRigEditor();
    const slider = await screen.findByLabelText('Output');

    // Act: drag without releasing the pointer
    fireEvent.change(slider, { target: { value: '-6' } });
    fireEvent.change(slider, { target: { value: '-12' } });

    // Assert: only the local draft moved
    expect(slider).toHaveValue('-12');
    expect(api.setRigNativeEffectParams).not.toHaveBeenCalled();

    // Act: release the pointer, then blur
    fireEvent.pointerUp(slider);
    fireEvent.blur(slider);

    // Assert: exactly one commit carrying the final draft value
    await waitFor(() => expect(api.setRigNativeEffectParams).toHaveBeenCalledTimes(1));
    expect(api.setRigNativeEffectParams).toHaveBeenCalledWith(
      rig.id,
      effect.id,
      { output_db: -12 },
      undefined,
    );

    // Act: adjust with the keyboard and release the key
    fireEvent.change(slider, { target: { value: '-3' } });
    fireEvent.keyUp(slider, { key: 'ArrowLeft' });

    // Assert: the keyboard adjustment commits once, with no pointer release
    await waitFor(() => expect(api.setRigNativeEffectParams).toHaveBeenCalledTimes(2));
    expect(api.setRigNativeEffectParams).toHaveBeenLastCalledWith(
      rig.id,
      effect.id,
      { output_db: -3 },
      undefined,
    );
    fireEvent.pointerUp(slider);
    expect(api.setRigNativeEffectParams).toHaveBeenCalledTimes(2);
  });

  it('switches modes with one empty-params commit and shows backend rejections', async () => {
    // Arrange
    const { api } = renderRigEditor();
    const mode = await screen.findByLabelText('Mode');
    expect(mode).toHaveValue('clean');
    expect(screen.getByRole('option', { name: 'Character' })).toBeInTheDocument();

    // Act
    fireEvent.change(mode, { target: { value: 'character' } });

    // Assert
    await waitFor(() => expect(api.setRigNativeEffectParams).toHaveBeenCalledTimes(1));
    expect(api.setRigNativeEffectParams).toHaveBeenCalledWith(
      rig.id,
      effect.id,
      {},
      {
        kind: 'compressor',
        mode: 'character',
      },
    );

    // Arrange: the next switch is rejected by the backend
    api.setRigNativeEffectParams = vi
      .fn()
      .mockRejectedValue(new Error('character mode does not support the sidechain send'));

    // Act
    fireEvent.change(screen.getByLabelText('Mode'), { target: { value: 'character' } });

    // Assert
    expect(await screen.findByRole('alert')).toHaveTextContent(
      'character mode does not support the sidechain send',
    );
  });
});
