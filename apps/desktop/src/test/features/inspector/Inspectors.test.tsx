import { createTestSession, TestSessionProvider } from '@/test/support/session-provider';
import { bindSessionRuntime } from '@/session/runtime';
import type { ReactElement, ReactNode } from 'react';
// @vitest-environment jsdom

import type { EditorSelection } from '@/model/editor-selection';
import type { ArrangementMutationResult, CreativeSession } from '@/model/generated';
import { canonicalState, defaultSession } from '@/native/preview/fixtures';
import { asAssetId, asTrackId, asTakeId, asRecordingSessionId, asClipId } from '@/model/ids';
import {
  createFakeNativeApi,
  type FakeNativeApi,
  fakeAudioStatus,
} from '@/test/support/fake-native-api';
import '@testing-library/jest-dom/vitest';
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { useState } from 'react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { AudioClipInspector } from '@/features/inspector/AudioClipInspector';
import { MidiClipInspector } from '@/features/inspector/MidiClipInspector';
import { TakeInspector } from '@/features/inspector/TakeInspector';
import { TrackInspector } from '@/features/inspector/TrackInspector';

afterEach(cleanup);

function recordingSession(): CreativeSession {
  const session = defaultSession();
  const rawId = asAssetId('asset:018f85b9-5fe1-7ef2-91d8-e6b4e665d41a');
  const processedId = asAssetId('asset:018f85b9-5fe1-7ef2-91d8-e6b4e665d41b');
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
  session.arrangement.takes.push({
    id: asTakeId('take:1'),
    sessionId: asRecordingSessionId('recording:1'),
    passId: 'pass:1',
    trackId: asTrackId('track:audio'),
    startTick: 0,
    durationTicks: 960,
    sourceStartSample: 0,
    sourceEndSample: 1_000,
    rawAudio: {
      assetId: rawId,
      sourceStartSample: 0,
      sourceEndSample: 1_000,
      tailEndSample: 1_000,
      sampleRate: 48_000,
    },
    processedAudio: {
      assetId: processedId,
      sourceStartSample: 128,
      sourceEndSample: 1_256,
      tailEndSample: 1_256,
      sampleRate: 48_000,
    },
  });
  for (const id of ['clip:a', 'clip:b']) {
    session.arrangement.audioClips.push({
      id: asClipId(id),
      name: id,
      trackId: asTrackId('track:audio'),
      assetId: rawId,
      startTick: 0,
      sourceRange: { start: 0, end: 1_000 },
      sourceSampleRate: 48_000,
      timelineDuration: { frames: 1_000, sampleRate: 48_000 },
      gainDb: 0,
      pan: 0,
      fadeIn: { frames: 0, sampleRate: 48_000 },
      fadeOut: { frames: 0, sampleRate: 48_000 },
      loopEnabled: false,
      muted: false,
      recordingTakeId: asTakeId('take:1'),
      fadeShape: 'equalPower',
      takeVariant: 'raw',
    });
  }
  session.arrangement.recordingSessions.push({
    id: asRecordingSessionId('recording:1'),
    startTick: 0,
    passIds: ['pass:1'],
    trackSlots: [
      {
        trackId: asTrackId('track:audio'),
        activeTakeId: asTakeId('take:1'),
        timelineClipId: asClipId('clip:a'),
      },
    ],
  });
  return session;
}

function renderWithSession(api: FakeNativeApi, element: ReactElement) {
  const testSession = createTestSession(api);
  return render(element, {
    wrapper: ({ children }: { children: ReactNode }) => (
      <TestSessionProvider api={api} session={testSession}>
        {children}
      </TestSessionProvider>
    ),
  });
}

describe('Arrange Inspectors', () => {
  it('surfaces Track operation failures in the Inspector status', async () => {
    const session = defaultSession();
    const track = {
      externalAudioSourceTrackIds: [],
      panLaw: 'equalPower' as const,
      id: asTrackId('track:instrument'),
      name: 'Keys',
      kind: 'instrument' as const,
      gainDb: 0,
      pan: 0,
      armed: false,
      monitoring: 'off' as const,
      midiInput: {},
      effects: [],
    };
    session.arrangement.tracks.push(track);
    const api = createFakeNativeApi({ bootstrapState: { canonical: canonicalState(session) } });
    api.setTrackMidiInput = vi.fn().mockRejectedValue(new Error('MIDI route failed'));

    renderWithSession(
      api,
      <TrackInspector
        track={track}
        session={session}
        audio={fakeAudioStatus()}
        onOpenDevices={() => undefined}
      />,
    );

    fireEvent.change(screen.getByLabelText('MIDI channel'), { target: { value: '1' } });
    expect(await screen.findByRole('alert')).toHaveTextContent('MIDI route failed');
  });

  it('edits Clip position and length for Audio and MIDI Clips', async () => {
    // Arrange
    const session = recordingSession();
    session.arrangement.midiClips.push({
      instrumentControlEvents: [],
      id: asClipId('midi:1'),
      name: 'Phrase',
      trackId: asTrackId('track:instrument'),
      startTick: 0,
      durationTicks: 3_840,
      notes: [],
      events: [],
      muted: false,
      loopEnabled: false,
    });
    const api = createFakeNativeApi({ bootstrapState: { canonical: canonicalState(session) } });
    api.updateMidiClip = vi.fn().mockResolvedValue(api.mutationResult(session));
    api.updateAudioClip = vi.fn().mockResolvedValue(api.mutationResult(session));
    const clipProps = {
      session,
      selectedClipIds: [asClipId('midi:1')],
      setSelectedClipIds: () => undefined,
    };
    const audioView = renderWithSession(
      api,
      <AudioClipInspector {...clipProps} selectedClipIds={[asClipId('clip:a')]} />,
    );
    const start = screen.getByLabelText('Start');

    // Act: move the Audio Clip by bars.
    fireEvent.change(start, { target: { value: '2' } });
    fireEvent.blur(start);

    // Assert: the length stays derived from the recorded audio.
    await waitFor(() =>
      expect(api.updateAudioClip).toHaveBeenCalledWith('clip:a', { startTick: 3_840 }),
    );
    expect(screen.getByText('0.0.040')).toBeInTheDocument();

    // Act: commit a new MIDI Clip start and discard a cancelled length edit.
    audioView.rerender(<MidiClipInspector {...clipProps} />);
    const midiStart = screen.getByLabelText('Start');
    const midiLength = screen.getByLabelText('Length');
    fireEvent.change(midiStart, { target: { value: '3.2' } });
    fireEvent.keyDown(midiStart, { key: 'Enter' });
    fireEvent.blur(midiStart);
    fireEvent.change(midiLength, { target: { value: '9' } });
    fireEvent.keyDown(midiLength, { key: 'Escape' });
    fireEvent.blur(midiLength);

    // Assert
    expect(midiStart).toHaveValue('1.1.000');
    expect(midiLength).toHaveValue('1.0.000');
    expect(api.updateMidiClip).toHaveBeenCalledTimes(1);
    expect(api.updateMidiClip).toHaveBeenCalledWith('midi:1', { startTick: 2 * 3_840 + 960 });
  });

  it('toggles MIDI Clip playback and deletes it from the header', async () => {
    // Arrange
    const session = defaultSession();
    session.arrangement.midiClips.push({
      instrumentControlEvents: [],
      id: asClipId('midi:1'),
      name: 'Phrase',
      trackId: asTrackId('track:instrument'),
      startTick: 0,
      durationTicks: 3_840,
      notes: [],
      events: [],
      muted: false,
      loopEnabled: true,
    });
    const api = createFakeNativeApi({ bootstrapState: { canonical: canonicalState(session) } });
    api.updateMidiClip = vi.fn().mockResolvedValue(api.mutationResult(session));
    api.removeTimelineClips = vi.fn().mockResolvedValue(api.mutationResult(session));
    const setSelectedClipIds = vi.fn();
    renderWithSession(
      api,
      <MidiClipInspector
        session={session}
        selectedClipIds={[asClipId('midi:1')]}
        setSelectedClipIds={setSelectedClipIds}
      />,
    );

    // Act
    fireEvent.click(screen.getByRole('button', { name: 'Mute clip' }));
    fireEvent.click(screen.getByRole('button', { name: 'Loop clip' }));
    vi.mocked(api.removeTimelineClips).mockRejectedValueOnce(new Error('MIDI deletion failed'));
    fireEvent.click(screen.getByRole('button', { name: 'Clip actions' }));
    fireEvent.click(screen.getByRole('menuitem', { name: 'Delete' }));
    expect(await screen.findByText('MIDI deletion failed')).toBeInTheDocument();
    expect(setSelectedClipIds).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: 'Clip actions' }));
    fireEvent.click(screen.getByRole('menuitem', { name: 'Delete' }));

    // Assert
    expect(api.updateMidiClip).toHaveBeenCalledWith('midi:1', { muted: true });
    expect(api.updateMidiClip).toHaveBeenCalledWith('midi:1', { loopEnabled: false });
    expect(api.removeTimelineClips).toHaveBeenCalledWith([], ['midi:1']);
    await waitFor(() => expect(setSelectedClipIds).toHaveBeenCalledWith([]));
    expect(screen.queryByRole('menu')).not.toBeInTheDocument();

    vi.mocked(api.updateMidiClip).mockRejectedValueOnce(new Error('MIDI edit failed'));
    fireEvent.click(screen.getByRole('button', { name: 'Mute clip' }));
    expect(await screen.findByText('MIDI edit failed')).toBeInTheDocument();
  });

  it('commits Clip gain from the keyboard and typed values, and discards a cancelled edit', async () => {
    // Arrange
    const session = recordingSession();
    const api = createFakeNativeApi({ bootstrapState: { canonical: canonicalState(session) } });
    api.updateAudioClip = vi.fn().mockResolvedValue(api.mutationResult(session));
    renderWithSession(
      api,
      <AudioClipInspector
        session={session}
        selectedClipIds={[asClipId('clip:a')]}
        setSelectedClipIds={() => undefined}
      />,
    );
    const slider = screen.getByLabelText('Clip gain');

    // Act
    fireEvent.change(slider, { target: { value: '-6' } });
    fireEvent.keyUp(slider, { key: 'ArrowLeft' });
    await waitFor(() => expect(api.updateAudioClip).toHaveBeenCalledTimes(1));
    fireEvent.click(screen.getByRole('button', { name: 'Edit clip gain' }));
    const typed = screen.getByRole('spinbutton', { name: 'Edit clip gain' });
    fireEvent.change(typed, { target: { value: '3.2' } });
    fireEvent.blur(typed);
    await waitFor(() => expect(api.updateAudioClip).toHaveBeenCalledTimes(2));
    fireEvent.click(screen.getByRole('button', { name: 'Edit clip gain' }));
    const cancelled = screen.getByRole('spinbutton', { name: 'Edit clip gain' });
    fireEvent.change(cancelled, { target: { value: '9' } });
    fireEvent.keyDown(cancelled, { key: 'Escape' });
    fireEvent.blur(cancelled);
    fireEvent.click(screen.getByRole('button', { name: 'Edit clip gain' }));
    const clamped = screen.getByRole('spinbutton', { name: 'Edit clip gain' });
    expect(clamped).toHaveAttribute('min', '-90');
    expect(clamped).toHaveAttribute('max', '24');
    fireEvent.change(clamped, { target: { value: '-100' } });
    fireEvent.blur(clamped);
    await waitFor(() => expect(api.updateAudioClip).toHaveBeenCalledTimes(3));

    // Assert
    expect(api.updateAudioClip).toHaveBeenNthCalledWith(1, 'clip:a', { gainDb: -6 });
    expect(api.updateAudioClip).toHaveBeenNthCalledWith(2, 'clip:a', { gainDb: 3.2 });
    expect(api.updateAudioClip).toHaveBeenNthCalledWith(3, 'clip:a', { gainDb: -90 });
    expect(api.updateAudioClip).toHaveBeenCalledTimes(3);
    expect(screen.getByRole('button', { name: 'Edit clip gain' })).toHaveTextContent('+0.0 dB');
  });

  it('follows external Audio Clip updates in untouched fields', async () => {
    // Arrange
    const session = recordingSession();
    const api = createFakeNativeApi({ bootstrapState: { canonical: canonicalState(session) } });
    const updated = structuredClone(session);
    updated.arrangement.audioClips[0]!.name = 'Renamed elsewhere';
    updated.arrangement.audioClips[0]!.fadeIn = { frames: 480, sampleRate: 48_000 };
    updated.arrangement.audioClips[0]!.fadeOut = { frames: 960, sampleRate: 48_000 };
    api.updateAudioClip = vi.fn().mockResolvedValue(api.mutationResult(updated));
    const props = {
      selectedClipIds: [asClipId('clip:a')],
      setSelectedClipIds: () => undefined,
    };
    const view = renderWithSession(api, <AudioClipInspector session={session} {...props} />);

    // Act: replace the canonical Clip while the same Clip stays selected
    view.rerender(
      <TestSessionProvider api={api} session={createTestSession(api)}>
        <AudioClipInspector session={updated} {...props} />
      </TestSessionProvider>,
    );
    await waitFor(() =>
      expect(screen.getByLabelText('Clip name')).toHaveValue('Renamed elsewhere'),
    );
    const fades = screen.getAllByRole('spinbutton');
    expect(fades.map((input) => (input as HTMLInputElement).value)).toEqual(['10', '20']);

    // Act / Assert: editing uses the updated canonical value as the commit baseline
    fireEvent.change(screen.getByLabelText('Clip name'), { target: { value: 'Edited' } });
    fireEvent.blur(screen.getByLabelText('Clip name'));
    await waitFor(() =>
      expect(api.updateAudioClip).toHaveBeenCalledWith('clip:a', { name: 'Edited' }),
    );
  });

  it('does not stop native audition when no take preview is active', () => {
    // Arrange
    const session = recordingSession();
    const api = createFakeNativeApi({ bootstrapState: { canonical: canonicalState(session) } });
    const view = renderWithSession(
      api,
      <TakeInspector
        session={session}
        selection={{ kind: 'track', trackId: asTrackId('track:audio') }}
        recordingActive
        recordingCommandPending={false}
        onRecordAnotherTake={() => undefined}
      />,
    );

    // Act
    view.unmount();

    // Assert
    expect(api.calls).not.toContain('stopTakeComparison');
    expect(api.calls).not.toContain('stopPreview');
  });

  it('keeps a typed Audio Clip name while its commit is pending and when it fails', async () => {
    // Arrange
    const session = recordingSession();
    const api = createFakeNativeApi({ bootstrapState: { canonical: canonicalState(session) } });
    let rejectUpdate: (error: Error) => void = () => undefined;
    api.updateAudioClip = vi.fn(
      () =>
        new Promise<ArrangementMutationResult>((_resolve, reject) => {
          rejectUpdate = reject;
        }),
    );
    renderWithSession(
      api,
      <AudioClipInspector
        session={session}
        selectedClipIds={[asClipId('clip:a')]}
        setSelectedClipIds={() => undefined}
      />,
    );
    const name = screen.getByLabelText('Clip name');

    // Act: blur while the update IPC is still pending
    fireEvent.change(name, { target: { value: 'Pending name' } });
    fireEvent.blur(name);

    // Assert: the typed value stays visible until the Host answers
    expect(name).toHaveValue('Pending name');
    await act(async () => rejectUpdate(new Error('Update failed')));
    expect(await screen.findByRole('alert')).toHaveTextContent('Update failed');
    expect(name).toHaveValue('Pending name');
  });

  it('changes Raw/Processed source only on the selected Clip', async () => {
    const initial = recordingSession();
    const canonical = structuredClone(initial);
    canonical.arrangement.audioClips[0]!.takeVariant = 'processed';
    const api = createFakeNativeApi({
      bootstrapState: { canonical: canonicalState(initial) },
      responses: {
        setAudioClipTakeVariant: () => api.mutationResult(canonical),
      },
    });
    function Harness() {
      const [session, setSession] = useState(initial);
      const [testSession] = useState(() =>
        createTestSession(api, {
          applyCanonical: (canonical) => setSession(canonical.session),
        }),
      );
      return (
        <>
          <TestSessionProvider api={api} session={testSession}>
            <AudioClipInspector
              session={session}
              selectedClipIds={[asClipId('clip:a')]}
              setSelectedClipIds={() => undefined}
            />
          </TestSessionProvider>
          <output data-testid="variants">
            {session.arrangement.audioClips.map((clip) => clip.takeVariant).join(',')}
          </output>
        </>
      );
    }
    renderWithSession(api, <Harness />);

    fireEvent.click(
      within(screen.getByRole('group', { name: 'Clip recording source' })).getByRole('button', {
        name: 'Processed',
      }),
    );

    await waitFor(() => expect(screen.getByTestId('variants')).toHaveTextContent('processed,raw'));
  });

  it('auditions a Take against its variant and stops when Native playback ends', async () => {
    const session = recordingSession();
    const api = createFakeNativeApi({ bootstrapState: { canonical: canonicalState(session) } });
    api.setResponse('startTakeComparison', () => {
      api.audio = { ...api.audio, previewing: true };
      return api.audio;
    });
    api.setResponse('switchTakeComparisonVariant', () => api.audio);
    const selection: EditorSelection = { kind: 'clips', clipIds: [asClipId('clip:a')] };
    const testSession = createTestSession(api);
    const stop = bindSessionRuntime(testSession);
    render(
      <TestSessionProvider api={api} session={testSession}>
        <TakeInspector
          session={session}
          selection={selection}
          recordingActive={false}
          recordingCommandPending={false}
          onRecordAnotherTake={() => undefined}
        />
      </TestSessionProvider>,
    );

    fireEvent.click(screen.getByRole('button', { name: 'Preview' }));
    await waitFor(() => expect(api.calls).toContain('startTakeComparison'));

    fireEvent.click(screen.getByRole('button', { name: 'Processed' }));
    await waitFor(() => expect(api.calls).toContain('switchTakeComparisonVariant'));
    expect(api.calls).not.toContain('setAudioClipTakeVariant');

    fireEvent.click(screen.getByRole('button', { name: 'Stop' }));
    await waitFor(() => expect(api.calls).toContain('stopTakeComparison'));
    await waitFor(() =>
      expect(screen.getByRole('button', { name: 'Preview' })).toBeInTheDocument(),
    );

    fireEvent.click(screen.getByRole('button', { name: 'Preview' }));
    await waitFor(() => expect(screen.getByRole('button', { name: 'Stop' })).toBeInTheDocument());

    act(() => {
      api.emitAudioStatus({ ...api.audio, previewing: false });
    });

    await waitFor(() =>
      expect(screen.getByRole('button', { name: 'Preview' })).toBeInTheDocument(),
    );
    stop();
  });

  it('switches between recording groups and records another take', async () => {
    const session = recordingSession();
    const firstTake = session.arrangement.takes[0]!;
    session.arrangement.takes.push({
      ...firstTake,
      id: asTakeId('take:2'),
      sessionId: asRecordingSessionId('recording:2'),
      passId: 'pass:2',
    });
    session.arrangement.recordingSessions.push({
      id: asRecordingSessionId('recording:2'),
      startTick: 960,
      passIds: ['pass:2'],
      trackSlots: [
        {
          trackId: asTrackId('track:audio'),
          activeTakeId: asTakeId('take:2'),
          timelineClipId: asClipId('clip:b'),
        },
      ],
    });
    const api = createFakeNativeApi({ bootstrapState: { canonical: canonicalState(session) } });
    const onRecordAnotherTake = vi.fn();
    renderWithSession(
      api,
      <TakeInspector
        session={session}
        selection={{ kind: 'track', trackId: asTrackId('track:audio') }}
        recordingActive={false}
        recordingCommandPending={false}
        onRecordAnotherTake={onRecordAnotherTake}
      />,
    );

    const groupSelector = screen.getByRole('combobox', { name: 'Recording group' });
    expect(groupSelector).toHaveValue('recording:2');
    expect(screen.getByText('CURRENT')).toBeInTheDocument();

    fireEvent.change(groupSelector, { target: { value: 'recording:1' } });
    await waitFor(() => expect(groupSelector).toHaveValue('recording:1'));

    fireEvent.click(screen.getByRole('button', { name: 'Record another take' }));
    expect(onRecordAnotherTake).toHaveBeenCalledWith('recording:1');
  });

  it('keeps MIDI Takes available without offering an audio preview', () => {
    const session = defaultSession();
    const midiTakeId = 'take:midi';
    const midiSessionId = 'recording:midi';
    const midiAssetId = asAssetId('asset:018f85b9-5fe1-7ef2-91d8-e6b4e665d41c');
    session.arrangement.tracks.push({
      externalAudioSourceTrackIds: [],
      panLaw: 'equalPower' as const,
      id: asTrackId('track:midi-take'),
      name: 'MIDI Take',
      kind: 'instrument',
      gainDb: 0,
      pan: 0,
      effects: [],
    });
    session.arrangement.takes.push({
      id: asTakeId(midiTakeId),
      sessionId: asRecordingSessionId(midiSessionId),
      passId: 'pass:midi',
      trackId: asTrackId('track:midi-take'),
      startTick: 0,
      durationTicks: 960,
      sourceStartSample: 0,
      sourceEndSample: 0,
      midiAssetId,
    });
    session.arrangement.midiClips.push({
      instrumentControlEvents: [],
      id: asClipId('clip:midi-take'),
      name: 'MIDI Take',
      trackId: asTrackId('track:midi-take'),
      startTick: 0,
      durationTicks: 960,
      notes: [],
      events: [],
      muted: false,
      loopEnabled: false,
      recordingTakeId: asTakeId(midiTakeId),
    });
    session.arrangement.recordingSessions.push({
      id: asRecordingSessionId(midiSessionId),
      startTick: 0,
      passIds: ['pass:midi'],
      trackSlots: [
        {
          trackId: asTrackId('track:midi-take'),
          activeTakeId: asTakeId('take:other'),
          timelineClipId: asClipId('clip:midi-take'),
        },
      ],
    });

    const api = createFakeNativeApi({ bootstrapState: { canonical: canonicalState(session) } });
    renderWithSession(
      api,
      <TakeInspector
        session={session}
        selection={{ kind: 'clips', clipIds: [asClipId('clip:midi-take')] }}
        recordingActive={false}
        recordingCommandPending={false}
        onRecordAnotherTake={() => undefined}
      />,
    );

    expect(screen.getByText('MIDI')).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Preview' })).not.toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Use Take 1' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Place copy' })).toBeInTheDocument();
  });
});
