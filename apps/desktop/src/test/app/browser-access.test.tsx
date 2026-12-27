// @vitest-environment jsdom

import '@testing-library/jest-dom/vitest';
import { act, cleanup, createEvent, fireEvent, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { asClipId, asDeviceId, asTrackId } from '@/model/ids';
import {
  controlCommandWebAccess,
  type ControlCommandWebAccess,
} from '@/model/generated/ControlCommandWebAccess';
import { canonicalState, defaultSession } from '@/native/preview/fixtures';
import { createFakeNativeApi, fakeAudioStatus } from '@/test/support/fake-native-api';
import { renderDesktopApp } from '@/test/support/desktop-app';
import { stubResizeObserver } from '@/test/support/resize-observer';

const COMPUTER_ONLY_API_COMMANDS = {
  probeAudioDevices: 'audio.probe',
  enableMidiListening: 'midi.listening.enable',
  checkForAppUpdate: null,
  setLiveMidiTarget: 'midi.target.set',
  startScanJob: 'plugin.scan.start',
  retryStartupRuntime: 'audio.startup-retry',
} as const satisfies Record<string, keyof ControlCommandWebAccess | null>;

const COMPUTER_ONLY_CALLS = [
  ...Object.entries(COMPUTER_ONLY_API_COMMANDS)
    .filter(
      ([, command]) => command === null || controlCommandWebAccess[command] === 'computerOnly',
    )
    .map(([method]) => method),
  'retryStartupRuntime',
];

function sessionWithInstrumentTrack() {
  const session = defaultSession();
  session.arrangement.tracks.push({
    externalAudioSourceTrackIds: [],
    panLaw: 'equalPower',
    id: asTrackId('track:instrument'),
    name: 'Keys',
    kind: 'instrument',
    gainDb: 0,
    pan: 0,
    effects: [],
    instrument: {
      id: asDeviceId('device:keys'),
      name: 'Keys',
      bypassed: false,
      midi: { transposeSemitones: 0, playableNotes: null, keyswitches: [] },
      source: {
        type: 'vst3',
        path: 'C:\\Plugins\\Keys.vst3',
        parameterValues: [],
        disabledPlaceholder: false,
      },
    },
  });
  return session;
}

/** Names of the operations that only exist at the computer. */
const COMPUTER_ONLY_CONTROL =
  /recording$|^record arm|^rig$|audio settings|^count-in|computer keyboard|^play tab$|import|export|score yaml|mixdown|^open .* editor$|^midi (input|channel)$|input monitoring|punch|check for updates|^re-scan$|^replace$|^relink|^preview/i;

function controlNames() {
  const controls = [...document.querySelectorAll('button, input, select, [role]')].filter(
    (control) => !control.querySelector('button, input, select, [role]'),
  );
  return controls.map((control) => {
    const name = control.getAttribute('aria-label') ?? control.textContent?.trim() ?? '';
    return control.getAttribute('role') === 'tab' ? `${name} tab` : name;
  });
}

/** Opens each surface that holds computer-only operations and collects the controls it adds. */
async function visitSurfaces(atComputer: boolean) {
  const session = sessionWithInstrumentTrack();
  session.arrangement.midiClips.push({
    id: asClipId('clip:midi'),
    trackId: asTrackId('track:instrument'),
    name: 'Phrase',
    startTick: 0,
    durationTicks: 3840,
    notes: [],
    loopEnabled: false,
    muted: false,
    events: [],
    instrumentControlEvents: [],
  });
  const api = createFakeNativeApi({
    atComputer,
    bootstrapState: { canonical: canonicalState(session) },
    missingDependencies: [
      {
        kind: 'asset',
        id: 'asset:lost',
        name: 'Lost',
        path: 'C:\\Lost.wav',
        usedBy: ['Keys'],
      },
    ],
  });
  const { container } = renderDesktopApp(api);
  await screen.findByRole('button', { name: 'Review…' });
  const surfaces: Record<string, string[]> = {};
  const computerOnly: Record<string, string[]> = {};
  const visit = (surface: string, open: () => void) => {
    open();
    surfaces[surface] = controlNames();
    computerOnly[surface] = surfaces[surface]!.filter((name) => COMPUTER_ONLY_CONTROL.test(name));
  };
  const click = (name: string | RegExp) => () =>
    fireEvent.click(screen.getByRole('button', { name }));
  const tab = (name: string) => () => fireEvent.click(screen.getByRole('tab', { name }));

  visit('top bar and timeline', () => undefined);
  visit('Inspector', () => {
    click('Inspector')();
    fireEvent.click(container.querySelector('[data-track-id="track:instrument"] aside')!);
  });
  visit('MIDI editor', tab('MIDI'));
  fireEvent.click(container.querySelector('[data-track-id="track:instrument"] aside')!);
  visit('Devices', tab('Devices'));
  visit('Mixer', tab('Mixer'));
  visit('ruler menu', () =>
    fireEvent.contextMenu(container.querySelector('[data-arrange-ruler]')!),
  );
  visit('Project menu', click(/^Project:/));
  visit('missing dependencies', click('Review…'));
  fireEvent.click(screen.getByRole('button', { name: 'Close' }));
  visit('command palette', () => fireEvent.keyDown(window, { key: 'k', ctrlKey: true }));
  visit('Showcase', () => fireEvent.click(screen.getByRole('button', { name: 'Showcase' })));
  return { surfaces, computerOnly };
}

function expectNoComputerOnlyCalls(calls: readonly string[]) {
  for (const name of COMPUTER_ONLY_CALLS) expect(calls).not.toContain(name);
}

beforeEach(() => {
  stubResizeObserver();
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe('app opened from a browser', () => {
  it('sends no computer-only command on startup or when a Track is selected', async () => {
    // Arrange
    const session = sessionWithInstrumentTrack();
    const api = createFakeNativeApi({
      atComputer: false,
      bootstrapState: { canonical: canonicalState(session) },
    });
    const { container } = renderDesktopApp(api);
    await waitFor(() => expect(screen.getByRole('main')).toBeInTheDocument());
    await waitFor(() => expect(api.calls).toContain('onAudioStatus'));
    await new Promise((resolve) => setTimeout(resolve, 200));

    // Assert: startup leaves out device probing, MIDI listening, updates, and restore scans.
    expectNoComputerOnlyCalls(api.calls);

    // Act: select the Track in the arrange view.
    const track = container.querySelector('[data-track-id="track:instrument"] aside')!;
    fireEvent.click(track);
    await waitFor(() =>
      expect(container.querySelector('[data-track-id="track:instrument"]')).toHaveAttribute(
        'data-selected',
        'true',
      ),
    );

    // Assert: selecting a Track does not arm live MIDI input on the computer.
    expectNoComputerOnlyCalls(api.calls);
  });

  it('shows no operation that needs the computer on any surface', async () => {
    // Act
    const desktop = await visitSurfaces(true);
    cleanup();
    const browser = await visitSurfaces(false);

    // Assert: every surface has computer-only controls on the Desktop app, and none in a browser.
    for (const [surface, desktopControls] of Object.entries(desktop.surfaces)) {
      const browserControls = browser.surfaces[surface] ?? [];
      expect(desktop.computerOnly[surface], surface).not.toEqual([]);
      expect(browser.computerOnly[surface], surface).toEqual([]);
      expect(
        browserControls.filter((name) => !desktopControls.includes(name)),
        surface,
      ).toEqual([]);
    }
  });

  it('refuses a MIDI file dragged onto the timeline', async () => {
    // Arrange
    const api = createFakeNativeApi({ atComputer: false });
    renderDesktopApp(api);
    const target = (await screen.findByText('Start arranging')).parentElement!;
    const dataTransfer = {
      types: ['Files'],
      files: [new File([], 'song.mid')],
      dropEffect: 'copy',
    };
    const over = createEvent.dragOver(target, { dataTransfer });

    // Act
    fireEvent(target, over);
    fireEvent.drop(target, { dataTransfer });

    // Assert
    expect(over.defaultPrevented).toBe(true);
    expect(dataTransfer.dropEffect).toBe('none');
    expect(api.calls).not.toContain('importMidiBytes');
  });

  it.each([
    { atComputer: true, notices: 1 },
    { atComputer: false, notices: 0 },
  ])(
    'explains silenced speakers only at the computer ($atComputer)',
    async ({ atComputer, notices }) => {
      // Arrange
      const audio = fakeAudioStatus({ deviceSilenced: true });
      const api = createFakeNativeApi({ atComputer, audio });

      // Act
      renderDesktopApp(api);
      await screen.findByText('Start arranging');
      await waitFor(() => expect(api.calls).toContain('onAudioStatus'));
      act(() => api.emitAudioStatus(audio));

      // Assert
      expect(
        screen.queryAllByText('Computer speakers are off while another device is listening'),
      ).toHaveLength(notices);
    },
  );
});
