// @vitest-environment jsdom

import { waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';
import { defaultSession } from '@/native/preview/fixtures';
import { createFakeNativeApi } from '@/test/support/fake-native-api';
import { bindSessionRuntime } from '@/session/runtime';
import { selectBoot } from '@/session/mirror/selectors';
import { createSession } from '@/session/session-context';

let unbind: (() => void) | undefined;
afterEach(() => {
  unbind?.();
  unbind = undefined;
});

async function setup() {
  const api = createFakeNativeApi();
  const session = createSession(api);
  const mirror = () => session.store.getState().mirror;
  unbind = bindSessionRuntime(session);
  await waitFor(() => expect(selectBoot(mirror())).not.toBeNull());
  return { api, session, mirror, transport: session.actions.transport };
}

describe('transport', () => {
  it('reports Starting until the native Playing status arrives', async () => {
    const { api, mirror, transport } = await setup();
    await transport.play();
    expect(api.calls).toContain('playTimeline');
    api.emitTransportStatus({ state: 'starting' });
    expect(mirror().transportStatus?.state).toBe('starting');
    api.emitTransportStatus({ state: 'playing' });
    expect(mirror().transportStatus?.state).toBe('playing');
    await transport.pause();
    expect(api.calls).toContain('pauseTimeline');
    api.emitTransportStatus({ state: 'paused' });
    expect(mirror().transportStatus?.state).toBe('paused');
    await transport.play();
    expect(api.calls.filter((call) => call === 'playTimeline')).toHaveLength(2);
  });

  it('stops a timeline play request before the playing status arrives', async () => {
    const { api, transport } = await setup();
    await transport.play();
    await transport.stop();
    expect(api.calls.filter((call) => call === 'playTimeline')).toHaveLength(1);
    expect(api.calls.filter((call) => call === 'stopTimeline')).toHaveLength(1);
  });

  it('moves a timeline play request to the start before the playing status arrives', async () => {
    const { api, transport } = await setup();
    await transport.play();
    await transport.goToStart();
    expect(api.calls.filter((call) => call === 'playTimeline')).toHaveLength(1);
    expect(api.calls.filter((call) => call === 'goToStartTimeline')).toHaveLength(1);
  });

  it('starts a newer Play intent while Stop is still pending', async () => {
    const { api, transport } = await setup();
    let resolveStop!: () => void;
    api.setResponse(
      'stopTimeline',
      () =>
        new Promise<void>((resolve) => {
          resolveStop = resolve;
        }),
    );
    await transport.play();
    api.emitTransportStatus({ state: 'playing' });
    const stopping = transport.stop();
    await waitFor(() => expect(api.calls).toContain('stopTimeline'));
    await transport.play();
    expect(api.calls.filter((call) => call === 'playTimeline')).toHaveLength(2);
    resolveStop();
    await stopping;
  });

  it('publishes a stopped transport discontinuity to the clock and playhead', async () => {
    const { api, mirror, transport } = await setup();
    api.emitTransportStatus({ timelineTick: 3_840, discontinuity: 2 });
    expect(mirror().transportDisplayTick).toBe(3_840);
    api.emitTransportStatus({ timelineTick: 0, discontinuity: 3 });
    expect(mirror().transportDisplayTick).toBe(0);
    expect(transport.playhead.current).toBe(0);
  });

  it('keeps the transport state when the Host repeats its status', async () => {
    // Arrange
    const { api, session, mirror } = await setup();
    api.emitTransportStatus({ timelineTick: 960 });
    const settled = mirror();
    let updates = 0;
    const stop = session.store.subscribe(() => (updates += 1));

    // Act
    api.emitTransportStatus({ timelineTick: 960 });

    // Assert
    stop();
    expect(updates).toBe(0);
    expect(mirror()).toBe(settled);
  });

  it('publishes a display tick only while the playhead moves', () => {
    // Arrange
    const api = createFakeNativeApi();
    const { store, actions } = createSession(api);
    const timebase = defaultSession().arrangement.timebase;
    let updates = 0;
    const stop = store.subscribe(() => (updates += 1));

    // Act: a stopped playhead stays on the same tick across frames.
    actions.transport.advance(1_000, timebase);
    actions.transport.advance(2_000, timebase);

    // Assert
    expect(updates).toBe(0);
    expect(store.getState().mirror.transportDisplayTick).toBe(0);
    stop();
  });

  it('restarts the playhead when the Active Project changes', async () => {
    const { api, session, mirror } = await setup();
    const boot = selectBoot(mirror())!;
    api.emitTransportStatus({ timelineTick: 3_840, discontinuity: 2 });
    expect(mirror().transportDisplayTick).toBe(3_840);
    session.store.dispatchHostEvent({
      type: 'projectActivated',
      activation: {
        projectState: { ...boot.projectState, activeProjectId: 'another-project' },
        canonical: {
          ...boot.canonical,
          projectId: 'another-project',
          sequence: boot.canonical.sequence + 1,
        },
        recovered: boot.recovered,
      },
    });
    expect(mirror().transportDisplayTick).toBe(0);
    expect(mirror().transportStatus).toBeNull();
  });
});
