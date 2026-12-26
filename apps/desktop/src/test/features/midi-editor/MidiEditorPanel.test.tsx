import { asClipId, asTrackId, asDeviceId } from '@/model/ids';
// @vitest-environment jsdom

import '@testing-library/jest-dom/vitest';
import { act, cleanup, fireEvent, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { ArrangementMutationResult, CreativeSession } from '@/model/generated';
import { TRACK_COLOR_PALETTE } from '@/model/track-color';
import type { MidiClip } from '@/model/generated';
import { canonicalState, defaultHistory, defaultSession } from '@/native/preview/fixtures';
import { MidiEditorPanel } from '@/features/midi-editor/MidiEditorPanel';
import { LANE_LABEL_WIDTH } from '@/features/midi-editor/model/pitch-grid';
import type { NoteLane } from '@/features/midi-editor/NoteLane';
import { createFakeNativeApi, type FakeNativeApi } from '@/test/support/fake-native-api';
import { createTestSession, renderWithSession } from '@/test/support/session-provider';
import { stubResizeObserver } from '@/test/support/resize-observer';
import { loadHistory } from '@/test/support/load-history';
import { renderWorkspace } from '@/test/support/workspace';

const noteLaneRenders = vi.hoisted(() => ({ count: 0 }));
vi.mock('@/features/midi-editor/NoteLane', async (importOriginal) => {
  const original = await importOriginal<{ NoteLane: typeof NoteLane }>();
  return {
    NoteLane: (props: Parameters<typeof original.NoteLane>[0]) => {
      noteLaneRenders.count += 1;
      return <original.NoteLane {...props} />;
    },
  };
});

let reportResize: () => void;
beforeEach(() => {
  reportResize = stubResizeObserver();
});
afterEach(cleanup);

function midiClip(id: string, startTick: number, lyric?: string): MidiClip {
  return {
    instrumentControlEvents: [],
    id: asClipId(id),
    name: 'Clip',
    trackId: asTrackId('track:1'),
    startTick,
    durationTicks: 3840,
    notes: [
      {
        id: 'note:1',
        note: 60,
        startTick: 100,
        durationTicks: 200,
        velocity: 96,
        channel: 1,
        ...(lyric === undefined ? {} : { lyric }),
      },
    ],
    events: [],
    muted: false,
    loopEnabled: false,
  };
}

function setup(
  startTick: number,
  lyric?: string,
  additionalClips: (Pick<MidiClip, 'id'> & Partial<MidiClip>)[] = [],
) {
  const clip = midiClip('clip:1', startTick, lyric);
  const session = defaultSession();
  session.arrangement.tracks.push({
    id: asTrackId('track:1'),
    name: 'Keys',
    kind: 'instrument',
    gainDb: 0,
    pan: 0,
    externalAudioSourceTrackIds: [],
    panLaw: 'equalPower',
    effects: [],
  });
  session.arrangement.midiClips = [
    clip,
    ...additionalClips.map((overrides) => ({ ...midiClip(overrides.id, startTick), ...overrides })),
  ];
  const api = createFakeNativeApi({ bootstrapState: { canonical: canonicalState(session) } });
  api.setResponse('getInstrumentMidiSettings', null);
  const addMidiNote = vi.fn(api.addMidiNote);
  const updateMidiNote = vi.fn(api.updateMidiNote);
  const updateMidiNotes = vi.fn(api.updateMidiNotes);
  const insertMidiNotes = vi.fn(api.insertMidiNotes);
  api.addMidiNote = addMidiNote;
  api.updateMidiNote = updateMidiNote;
  api.updateMidiNotes = updateMidiNotes;
  api.insertMidiNotes = insertMidiNotes;
  const testSession = createTestSession(api, { session });
  testSession.actions.workspace.openMidiEditor(clip.id);
  renderWithSession(<MidiEditorPanel />, { api, session: testSession });
  const lane = document.querySelector<HTMLElement>('[data-midi-lane]')!;
  Object.defineProperty(lane, 'getBoundingClientRect', {
    value: () => ({ left: 0, top: 0, width: 691.2, height: 1536 }),
  });
  return {
    clip,
    session: testSession,
    lane,
    addMidiNote,
    updateMidiNote,
    updateMidiNotes,
    insertMidiNotes,
    playhead: testSession.actions.transport.playhead,
  };
}

function positions(root: Element, selector: string) {
  return [...root.querySelectorAll<HTMLElement>(selector)].map((line) =>
    Number.parseFloat(line.style.left),
  );
}

describe('MidiEditorPanel', () => {
  it('cancels a velocity drag when the edited clip changes', async () => {
    const { session: testSession, updateMidiNotes } = setup(0, undefined, [
      { id: asClipId('clip:other') },
    ]);
    const velocityLane = document.querySelector<HTMLElement>('[data-velocity-lane]')!;
    vi.spyOn(velocityLane, 'getBoundingClientRect').mockReturnValue({ height: 88 } as DOMRect);
    const bar = velocityLane.querySelector<HTMLElement>('[data-velocity-note-id]')!;
    fireEvent.pointerDown(bar, { pointerId: 1, clientY: 40 });
    fireEvent.pointerMove(window, { pointerId: 1, clientY: 32 });

    act(() => testSession.actions.workspace.openMidiEditor(asClipId('clip:other')));
    fireEvent.pointerUp(window, { pointerId: 1, clientY: 32 });
    await act(async () => undefined);

    expect(updateMidiNotes).not.toHaveBeenCalled();
    expect(screen.getByLabelText('C4 velocity 96')).toBeInTheDocument();
  });

  it('fits an opened clip of up to four bars to the lane width, then steps the zoom', () => {
    // Arrange
    const { session: testSession } = setup(0, undefined, [
      { id: asClipId('clip:other') },
      { id: asClipId('clip:long'), durationTicks: 8 * 3840 },
    ]);
    const viewport = document.querySelector<HTMLElement>('[data-midi-pitch-viewport]')!;
    Object.defineProperty(viewport, 'clientWidth', { configurable: true, value: 1000 });
    const clipEnd = () =>
      Number.parseFloat(document.querySelector<HTMLElement>('[class*="clipEnd"]')!.style.left);
    const rowHeight = () =>
      Number.parseFloat(document.querySelector<HTMLElement>('[data-note-id]')!.style.height);

    // Act
    act(() => testSession.actions.workspace.openMidiEditor(asClipId('clip:other')));

    // Assert: the whole clip spans the lane width minus the key labels and margin.
    const usableWidth = 1000 - LANE_LABEL_WIDTH - 16;
    expect(clipEnd()).toBeCloseTo(usableWidth);

    // Act
    act(() => testSession.actions.workspace.openMidiEditor(asClipId('clip:long')));

    // Assert: an eight-bar clip opens with its first four bars in view.
    expect(clipEnd()).toBeCloseTo(usableWidth * 2);
    const timeBefore = clipEnd();
    const rowBefore = rowHeight();

    // Act
    fireEvent.click(screen.getByRole('button', { name: 'MIDI Editor zoom in' }));
    fireEvent.click(screen.getByRole('button', { name: 'MIDI Editor pitch zoom in' }));

    // Assert
    expect(clipEnd()).toBeCloseTo(timeBefore * 1.25);
    expect(rowHeight()).toBeCloseTo(rowBefore + 2);

    // Act
    fireEvent.click(screen.getByRole('button', { name: 'MIDI Editor zoom out' }));
    fireEvent.click(screen.getByRole('button', { name: 'MIDI Editor pitch zoom out' }));

    // Assert
    expect(clipEnd()).toBeCloseTo(timeBefore);
    expect(rowHeight()).toBeCloseTo(rowBefore);
  });

  it.each([1920, 2160])(
    'aligns all grid layers to Arrangement boundaries at clip tick %i',
    (startTick) => {
      // Arrange / Act
      const { lane } = setup(startTick);
      const velocity = document.querySelector('[data-velocity-lane]')!;
      const bar = (3840 - startTick) * 0.18;
      const beats = [2880, 3840, 4800, ...(startTick === 1920 ? [1920] : [5760])]
        .sort((a, b) => a - b)
        .map((tick) => (tick - startTick) * 0.18);

      // Assert
      expect(positions(lane, '[class*="barLine"]')).toEqual([bar]);
      expect(positions(velocity, '[class*="velocityBarLine"]')).toEqual([bar]);
      expect(positions(lane, '[class*="beatLine"]')).toEqual(beats);
      expect(positions(velocity, '[class*="velocityBeatLine"]')).toEqual(beats);
      const ruler = screen.getByLabelText('MIDI editor ruler');
      expect(positions(ruler, 'i:has(strong)').slice(1)).toEqual([bar]);
      fireEvent.change(screen.getByLabelText('Snap'), { target: { value: '1/8t' } });
      const subdivisions = positions(lane, '[data-grid-subdivision]');
      expect(subdivisions[0]).toBeCloseTo((startTick === 2160 ? 80 : 320) * 0.18);
      for (const left of subdivisions) {
        expect((startTick + left / 0.18) / 320).toBeCloseTo(
          Math.round((startTick + left / 0.18) / 320),
        );
      }
    },
  );

  it('renders the notes around the viewport and keeps the grabbed note while the view scrolls away', async () => {
    // Arrange: at 0.18 px/tick the notes sit at 0 px, across the view, and at 9,000 px.
    const note = (id: string, startTick: number, durationTicks: number) => ({
      id,
      note: 60,
      startTick,
      durationTicks,
      velocity: 96,
      channel: 1,
    });
    const { session: testSession } = setup(0, undefined, [
      {
        id: asClipId('clip:wide'),
        durationTicks: 96_000,
        notes: [note('start', 0, 480), note('sustained', 960, 48_000), note('end', 50_000, 480)],
      },
    ]);
    act(() => testSession.actions.workspace.openMidiEditor(asClipId('clip:wide')));
    const viewport = document.querySelector<HTMLElement>('[data-midi-pitch-viewport]')!;
    const shown = (attribute: string) =>
      [...document.querySelectorAll(`[${attribute}]`)].map((element) =>
        element.getAttribute(attribute),
      );
    const scrollTo = async (left: number) => {
      viewport.scrollLeft = left;
      fireEvent.scroll(viewport);
      await act(async () => {
        await new Promise(requestAnimationFrame);
      });
    };

    // Act
    Object.defineProperty(viewport, 'clientWidth', { configurable: true, value: 800 });
    act(() => reportResize());

    // Assert
    expect(shown('data-note-id')).toEqual(['start', 'sustained']);
    expect(shown('data-velocity-note-id')).toEqual(['start', 'sustained']);

    // Act
    fireEvent.pointerDown(document.querySelector('[data-note-id="start"]')!, { pointerId: 1 });
    await scrollTo(8_600);

    // Assert
    expect(shown('data-note-id')).toEqual(['start', 'sustained', 'end']);
    expect(shown('data-velocity-note-id')).toEqual(['sustained', 'end']);

    // Act
    fireEvent.pointerUp(window, { pointerId: 1 });

    // Assert
    expect(shown('data-note-id')).toEqual(['sustained', 'end']);
  });

  it('scrolls two pitch rows per mouse-wheel notch', () => {
    // Arrange
    setup(0);
    const viewport = document.querySelector<HTMLElement>('[data-midi-pitch-viewport]')!;
    viewport.scrollTop = 0;

    // Act
    const wheel = new WheelEvent('wheel', { deltaY: 100, cancelable: true });
    viewport.dispatchEvent(wheel);

    // Assert: the wheel moves two of the default 12 px pitch rows.
    expect(wheel.defaultPrevented).toBe(true);
    expect(viewport.scrollTop).toBe(24);
  });

  it('selects the notes identified by the committed edit', async () => {
    // Arrange
    const { lane, addMidiNote } = setup(0);
    addMidiNote.mockResolvedValue({
      canonical: canonicalState(defaultSession()),
      createdEntityIds: { midiNotes: ['note:1'] },
      projection: { state: 'notRequired' },
    });

    // Act
    fireEvent.doubleClick(lane, { clientX: 100, clientY: 804 });

    // Assert
    expect(await screen.findByLabelText('Selected MIDI note velocity')).toBeInTheDocument();
  });

  it('snaps creation, drawing, movement and right-edge resizing to the visible beat lines', () => {
    // Arrange
    const { lane, addMidiNote, updateMidiNote, updateMidiNotes, insertMidiNotes, playhead } = setup(
      2160,
      'き',
    );
    fireEvent.change(screen.getByLabelText('Snap'), { target: { value: '1/4' } });
    const note = lane.querySelector<HTMLElement>('[data-note-id="note:1"]')!;
    expect(note).toHaveAttribute('title', 'き (C4)');
    expect(note).toHaveTextContent('き');

    // Act / Assert: double-click and Draw use the same boundaries.
    fireEvent.doubleClick(lane, { clientX: 70, clientY: 804 });
    expect(addMidiNote).toHaveBeenLastCalledWith('clip:1', 720, 60, 960, 96, 1);
    fireEvent.click(screen.getByRole('button', { name: 'Draw' }));
    fireEvent.pointerDown(lane, { clientX: 70, clientY: 804, pointerId: 1 });
    fireEvent.pointerUp(window, { clientX: 320, clientY: 804, pointerId: 1 });
    expect(addMidiNote).toHaveBeenLastCalledWith('clip:1', 720, 60, 960, 96, 1);
    fireEvent.doubleClick(lane, { clientX: 320, clientY: 804 });
    expect(addMidiNote).toHaveBeenCalledTimes(2);

    fireEvent.click(screen.getByRole('button', { name: 'Pointer' }));
    fireEvent.pointerDown(note, { clientX: 100, clientY: 804, pointerId: 2 });
    fireEvent.pointerUp(window, { clientX: 170, clientY: 804, pointerId: 2 });
    expect(updateMidiNote).toHaveBeenLastCalledWith(
      'clip:1',
      'note:1',
      expect.objectContaining({ startTick: 720 }),
    );
    const resize = note.querySelector<HTMLElement>('[class*="resizeEnd"]')!;
    fireEvent.pointerDown(resize, { clientX: 100, clientY: 804, pointerId: 3 });
    fireEvent.pointerUp(window, { clientX: 250, clientY: 804, pointerId: 3 });
    expect(updateMidiNote).toHaveBeenLastCalledWith(
      'clip:1',
      'note:1',
      expect.objectContaining({ startTick: 100, durationTicks: 620 }),
    );

    fireEvent.pointerDown(note, { clientX: 100, clientY: 804, pointerId: 4 });
    fireEvent.pointerUp(window, { clientX: 100, clientY: 804, pointerId: 4 });
    fireEvent.click(note);
    fireEvent.keyDown(screen.getByLabelText('MIDI Editor'), { key: 'ArrowRight' });
    expect(updateMidiNotes).toHaveBeenLastCalledWith('clip:1', [
      { noteId: 'note:1', patch: { startTick: 720, note: 60 } },
    ]);
    playhead.current = 2160 + 350;
    fireEvent.keyDown(screen.getByLabelText('MIDI Editor'), { key: 'c', ctrlKey: true });
    fireEvent.keyDown(screen.getByLabelText('MIDI Editor'), { key: 'v', ctrlKey: true });
    expect(insertMidiNotes).toHaveBeenLastCalledWith('clip:1', [
      { pitch: 60, startTick: 720, durationTicks: 200, velocity: 96, channel: 1, lyric: 'き' },
    ]);
  });

  it('resizes from the start edge, places freely with Alt, copies on Ctrl-drag and reuses the last length', () => {
    // Arrange
    const { lane, addMidiNote, updateMidiNote, insertMidiNotes } = setup(2160);
    fireEvent.change(screen.getByLabelText('Snap'), { target: { value: '1/4' } });
    const note = lane.querySelector<HTMLElement>('[data-note-id="note:1"]')!;
    expect(note).toHaveAttribute('title', 'C4');
    expect(note).toHaveTextContent('C4');
    const resizeStart = note.querySelector<HTMLElement>('[class*="resizeStart"]')!;

    // Act
    fireEvent.pointerDown(resizeStart, { clientX: 18, clientY: 804, pointerId: 1 });
    fireEvent.pointerUp(window, { clientX: 27, clientY: 804, pointerId: 1, altKey: true });
    fireEvent.doubleClick(lane, { clientX: 70, clientY: 804 });
    fireEvent.pointerDown(note, { clientX: 100, clientY: 804, pointerId: 2, ctrlKey: true });
    fireEvent.pointerUp(window, { clientX: 170, clientY: 804, pointerId: 2 });

    // Assert
    expect(updateMidiNote).toHaveBeenCalledTimes(1);
    expect(updateMidiNote).toHaveBeenLastCalledWith(
      'clip:1',
      'note:1',
      expect.objectContaining({ startTick: 150, durationTicks: 150 }),
    );
    expect(addMidiNote).toHaveBeenLastCalledWith('clip:1', 720, 60, 150, 96, 1);
    expect(insertMidiNotes).toHaveBeenLastCalledWith('clip:1', [
      { pitch: 60, startTick: 720, durationTicks: 200, velocity: 96, channel: 1 },
    ]);
  });

  it('keeps a held preview note sounding while the editor re-renders', () => {
    // Arrange: an Instrument Track that can preview, and a playhead the panel reads.
    const clip: MidiClip = {
      instrumentControlEvents: [],
      id: asClipId('clip:1'),
      name: 'Clip',
      trackId: asTrackId('track:1'),
      startTick: 0,
      durationTicks: 3_840,
      notes: [],
      events: [],
      muted: false,
      loopEnabled: false,
    };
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
        id: asDeviceId('device:1'),
        name: 'Fake Synth',
        bypassed: false,
        midi: { transposeSemitones: 0, playableNotes: null, keyswitches: [] },
        source: {
          type: 'vst3',
          path: 'C:/Plugins/Fake.vst3',
          parameterValues: [],
          disabledPlaceholder: false,
        },
      },
      effects: [],
    });
    session.arrangement.midiClips = [clip];
    const api = createFakeNativeApi({ bootstrapState: { canonical: canonicalState(session) } });
    api.setResponse('getInstrumentMidiSettings', null);
    const sendMidi = vi.spyOn(api, 'sendMidiToTrack');
    const panicMidi = vi.spyOn(api, 'panicMidiTrack');
    const testSession = createTestSession(api, { session });
    testSession.actions.workspace.openMidiEditor(clip.id);
    renderWithSession(<MidiEditorPanel />, { api, session: testSession });
    const key = screen.getByRole('button', { name: 'Preview C4' });

    // Act: hold the key, then move the playhead so the panel renders again.
    fireEvent.pointerDown(key, { pointerId: 1 });
    act(() => {
      testSession.actions.transport.seekLocally(480);
    });

    // Assert: the held note is neither released nor panicked by the re-render.
    expect(sendMidi).toHaveBeenCalledTimes(1);
    expect(sendMidi).toHaveBeenLastCalledWith('track:1', [0x90, 60, 96]);
    expect(panicMidi).not.toHaveBeenCalled();

    // Act
    fireEvent.pointerUp(key, { pointerId: 1 });

    // Assert: the release sends the matching note off.
    expect(sendMidi).toHaveBeenLastCalledWith('track:1', [0x80, 60, 0]);
    expect(panicMidi).not.toHaveBeenCalled();
  });

  it('creates a note off the grid with Alt, like every other placement', () => {
    // Arrange
    const { lane, addMidiNote } = setup(2160);
    fireEvent.change(screen.getByLabelText('Snap'), { target: { value: '1/4' } });

    // Act
    fireEvent.doubleClick(lane, { clientX: 70, clientY: 804 });
    fireEvent.doubleClick(lane, { clientX: 100, clientY: 804, altKey: true });

    // Assert: the snapped start lands on 720, the free one keeps its raw tick.
    expect(addMidiNote).toHaveBeenNthCalledWith(1, 'clip:1', 720, 60, 960, 96, 1);
    expect(addMidiNote).toHaveBeenNthCalledWith(2, 'clip:1', 556, 60, 960, 96, 1);
  });

  it('keeps the MIDI editor view following the playhead during playback', async () => {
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
    session.arrangement.midiClips.push({
      instrumentControlEvents: [],
      id: asClipId('clip:follow'),
      name: 'Follow',
      trackId: asTrackId('track:instrument'),
      startTick: 0,
      durationTicks: 1_920,
      notes: [],
      events: [],
      muted: false,
      loopEnabled: false,
    });
    const api = createFakeNativeApi({ bootstrapState: { canonical: canonicalState(session) } });
    const { container } = renderWorkspace(api, { session });
    fireEvent.doubleClick(container.querySelector('[data-clip-id="clip:follow"]')!);
    await screen.findByLabelText('MIDI Editor');
    const viewport = document.querySelector('[data-midi-pitch-viewport]') as HTMLDivElement;
    Object.defineProperty(viewport, 'clientWidth', { configurable: true, value: 800 });
    Object.defineProperty(viewport, 'scrollWidth', { configurable: true, value: 2_000 });

    vi.useFakeTimers({ toFake: ['requestAnimationFrame', 'performance'] });
    try {
      // At 0.18 px/tick the follow line (800 px * 0.32) is crossed after 427 px,
      // i.e. while the playhead is still inside the 1,920-tick clip.
      await act(async () => {
        api.emitTransportStatus({ state: 'playing', timelineTick: 600, discontinuity: 1 });
        await vi.advanceTimersByTimeAsync(0);
      });
      expect(viewport.scrollLeft).toBe(0);
      const before = noteLaneRenders.count;

      await act(async () => {
        await vi.advanceTimersByTimeAsync(500);
      });
      expect(viewport.scrollLeft).toBeGreaterThan(0);
      expect(noteLaneRenders.count).toBe(before);
    } finally {
      vi.useRealTimers();
    }
  });

  it('deletes a selected note from the MIDI editor context menu', async () => {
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
    session.arrangement.midiClips.push({
      instrumentControlEvents: [],
      id: asClipId('clip:midi-range'),
      name: 'MIDI Range',
      trackId: asTrackId('track:instrument'),
      startTick: 0,
      durationTicks: 1_920,
      notes: [
        { id: 'note:low', note: 0, startTick: 0, durationTicks: 240, velocity: 1, channel: 0 },
        {
          id: 'note:high',
          note: 127,
          startTick: 480,
          durationTicks: 240,
          velocity: 127,
          channel: 0,
        },
      ],
      events: [],
      muted: false,
      loopEnabled: false,
    });
    const api = createFakeNativeApi({ bootstrapState: { canonical: canonicalState(session) } });
    const { container } = renderWorkspace(api, { session });

    fireEvent.doubleClick(container.querySelector('[data-clip-id="clip:midi-range"]')!);
    const editor = await screen.findByLabelText('MIDI Editor');
    const highNote = editor.querySelector('[data-note-id="note:high"]')!;
    fireEvent.click(highNote);

    expect(
      [...editor.querySelectorAll('[data-note-id]')].filter((note) =>
        note.className.includes('selected'),
      ),
    ).toHaveLength(1);
    expect(screen.getByLabelText('Selected MIDI note velocity')).toHaveValue('127');

    fireEvent.keyDown(screen.getByLabelText('Selected MIDI note velocity'), { key: 'Delete' });
    expect(api.calls).not.toContain('removeMidiNote');

    fireEvent.contextMenu(highNote, { clientX: 120, clientY: 80 });
    expect(api.calls).not.toContain('removeMidiNote');
    fireEvent.click(screen.getByRole('menuitem', { name: 'Delete' }));
    expect(api.calls).toContain('removeMidiNotes');
  });

  it('quantizes only the notes that sit off the grid', async () => {
    // Arrange: one Clip holds a note on the grid, another an off-grid note.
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
    session.arrangement.midiClips.push(
      {
        instrumentControlEvents: [],
        id: asClipId('clip:quantize'),
        name: 'Quantize',
        trackId: asTrackId('track:instrument'),
        startTick: 2200,
        durationTicks: 1_920,
        notes: [
          {
            id: 'note:off-grid',
            note: 60,
            startTick: 240,
            durationTicks: 240,
            velocity: 96,
            channel: 0,
          },
        ],
        events: [],
        muted: false,
        loopEnabled: false,
      },
      {
        instrumentControlEvents: [],
        id: asClipId('clip:quantize-aligned'),
        name: 'Quantize aligned',
        trackId: asTrackId('track:instrument'),
        startTick: 2200,
        durationTicks: 1_920,
        notes: [
          {
            id: 'note:on-grid',
            note: 60,
            startTick: 200,
            durationTicks: 240,
            velocity: 96,
            channel: 0,
          },
        ],
        events: [],
        muted: false,
        loopEnabled: false,
      },
    );
    const api = createFakeNativeApi({ bootstrapState: { canonical: canonicalState(session) } });
    let finishQuantize: ((next: ArrangementMutationResult) => void) | undefined;
    api.quantizeMidiNotes = async (_clipId, _noteIds, _gridTicks) => {
      api.calls.push('quantizeMidiNotes');
      return new Promise<ArrangementMutationResult>((resolve) => {
        finishQuantize = resolve;
      });
    };
    const { container } = renderWorkspace(api, { session });

    // Act: quantize the note that already sits on the grid.
    fireEvent.doubleClick(container.querySelector('[data-clip-id="clip:quantize-aligned"]')!);
    const editor = await screen.findByLabelText('MIDI Editor');
    fireEvent.click(editor.querySelector('[data-note-id="note:on-grid"]')!);
    fireEvent.click(within(editor).getByRole('button', { name: 'Quantize' }));

    // Assert
    await screen.findByText('Selected notes are already on the grid');
    expect(api.calls).not.toContain('quantizeMidiNotes');

    // Act: open the off-grid Clip, select the note, and hit Quantize.
    fireEvent.doubleClick(container.querySelector('[data-clip-id="clip:quantize"]')!);
    const offGridNote = await waitFor(() => {
      const note = container.querySelector('[data-note-id="note:off-grid"]');
      expect(note).not.toBeNull();
      return note as HTMLElement;
    });
    fireEvent.click(offGridNote);
    fireEvent.click(
      within(screen.getByLabelText('MIDI Editor')).getByRole('button', { name: 'Quantize' }),
    );

    // Assert
    await waitFor(() => expect(finishQuantize).toBeDefined());
    expect(screen.queryByText('Quantized 1 note to 1/16')).not.toBeInTheDocument();
    finishQuantize!(api.mutationResult(session));
    await screen.findByText('Quantized 1 note to 1/16');
    expect(api.calls.filter((call) => call === 'quantizeMidiNotes')).toHaveLength(1);
  });

  it('keeps MIDI note editing shortcuts inside the focused editor', async () => {
    const session = defaultSession();
    session.arrangement.tracks.push({
      externalAudioSourceTrackIds: [],
      panLaw: 'equalPower' as const,
      id: asTrackId('track:instrument-shortcuts'),
      name: 'Instrument Shortcuts',
      kind: 'instrument',
      gainDb: 0,
      pan: 0,
      effects: [],
    });
    session.arrangement.midiClips.push({
      instrumentControlEvents: [],
      id: asClipId('clip:shortcuts'),
      name: 'Shortcuts',
      trackId: asTrackId('track:instrument-shortcuts'),
      startTick: 0,
      durationTicks: 1_920,
      notes: [
        {
          id: 'note:shortcut-a',
          note: 60,
          startTick: 0,
          durationTicks: 240,
          velocity: 96,
          channel: 0,
        },
        {
          id: 'note:shortcut-b',
          note: 64,
          startTick: 480,
          durationTicks: 240,
          velocity: 96,
          channel: 0,
        },
      ],
      events: [],
      muted: false,
      loopEnabled: false,
    });
    const api = createFakeNativeApi({
      bootstrapState: { canonical: canonicalState(session) },
    });
    let updateArgs: Parameters<FakeNativeApi['updateMidiNotes']> | undefined;
    api.updateMidiNotes = async (...args) => {
      updateArgs = args;
      api.calls.push('updateMidiNotes');
      return api.mutationResult(session);
    };
    const { container } = renderWorkspace(api, { session });

    fireEvent.doubleClick(container.querySelector('[data-clip-id="clip:shortcuts"]')!);
    const editor = await screen.findByLabelText('MIDI Editor');
    fireEvent.keyDown(editor, { key: 'a', ctrlKey: true });

    expect(
      [...editor.querySelectorAll('[data-note-id]')].every((note) =>
        note.className.includes('selected'),
      ),
    ).toBe(true);

    fireEvent.keyDown(editor, { key: 'ArrowDown', shiftKey: true });

    await waitFor(() => expect(updateArgs).toBeDefined());
    expect(updateArgs?.[1].map((update) => update.patch.note)).toEqual([48, 52]);

    fireEvent.keyDown(editor, { key: 'Delete' });

    expect(api.calls).toContain('removeMidiNotes');
    expect(api.calls).not.toContain('removeTimelineClips');
  });

  it('uses Pointer blank clicks for selection and Draw drags for note creation', async () => {
    const session = defaultSession();
    session.arrangement.tracks.push({
      externalAudioSourceTrackIds: [],
      panLaw: 'equalPower' as const,
      id: asTrackId('track:instrument-draw'),
      name: 'Instrument Draw',
      kind: 'instrument',
      gainDb: 0,
      pan: 0,
      effects: [],
    });
    session.arrangement.midiClips.push({
      instrumentControlEvents: [],
      id: asClipId('clip:draw'),
      name: 'Draw',
      trackId: asTrackId('track:instrument-draw'),
      startTick: 0,
      durationTicks: 1_920,
      notes: [],
      events: [],
      muted: false,
      loopEnabled: false,
    });
    const api = createFakeNativeApi({ bootstrapState: { canonical: canonicalState(session) } });
    let addArgs: Parameters<FakeNativeApi['addMidiNote']> | undefined;
    api.addMidiNote = async (...args) => {
      addArgs = args;
      api.calls.push('addMidiNote');
      return api.mutationResult(session);
    };
    const { container } = renderWorkspace(api, { session });
    fireEvent.doubleClick(container.querySelector('[data-clip-id="clip:draw"]')!);
    const editor = await screen.findByLabelText('MIDI Editor');
    const lane = editor.querySelector('[data-midi-lane]')!;
    Object.defineProperty(lane, 'getBoundingClientRect', {
      value: () => ({ left: 0, top: 0, right: 400, bottom: 1_536, width: 400, height: 1_536 }),
    });

    fireEvent.pointerDown(lane, { clientX: 100, clientY: 804, pointerId: 1 });
    fireEvent.pointerUp(window, { clientX: 100, clientY: 804, pointerId: 1 });
    expect(api.calls).not.toContain('addMidiNote');

    fireEvent.click(within(editor).getByRole('button', { name: 'Draw' }));
    fireEvent.pointerDown(lane, { clientX: 100, clientY: 804, pointerId: 2 });
    fireEvent.pointerMove(window, { clientX: 160, clientY: 804, pointerId: 2 });
    const drawPreview = editor.querySelector('[class*="drawPreview"]') as HTMLElement;
    expect(Number.parseFloat(drawPreview.style.top)).toBe(804);
    fireEvent.pointerUp(window, { clientX: 160, clientY: 804, pointerId: 2 });

    await waitFor(() => expect(addArgs).toBeDefined());
    expect(addArgs?.[2]).toBe(60);
    expect(addArgs?.[3]).toBeGreaterThan(0);
    expect(addArgs?.[4]).toBe(96);
  });

  it('auditions a newly placed note on the active instrument', async () => {
    const session = defaultSession();
    session.arrangement.tracks.push({
      externalAudioSourceTrackIds: [],
      panLaw: 'equalPower' as const,
      id: asTrackId('track:audition'),
      name: 'Audition Track',
      kind: 'instrument',
      gainDb: 0,
      pan: 0,
      instrument: {
        id: asDeviceId('device:audition'),
        name: 'Fake Synth',
        bypassed: false,
        midi: { transposeSemitones: 0, playableNotes: null, keyswitches: [] },
        source: {
          type: 'vst3',
          path: 'C:\\Plugins\\FakeSynth.vst3',
          parameterValues: [],
          disabledPlaceholder: false,
        },
      },
      effects: [],
    });
    session.arrangement.midiClips.push({
      instrumentControlEvents: [],
      id: asClipId('clip:audition'),
      name: 'Audition Clip',
      trackId: asTrackId('track:audition'),
      startTick: 0,
      durationTicks: 1_920,
      notes: [],
      events: [],
      muted: false,
      loopEnabled: false,
    });
    const api = createFakeNativeApi({ bootstrapState: { canonical: canonicalState(session) } });
    const sent: { trackId: string; bytes: number[] }[] = [];
    api.sendMidiToTrack = async (trackId, bytes) => {
      api.calls.push('sendMidiToTrack');
      sent.push({ trackId, bytes });
    };
    const { container } = renderWorkspace(api, { session });
    fireEvent.doubleClick(container.querySelector('[data-clip-id="clip:audition"]')!);
    const editor = await screen.findByLabelText('MIDI Editor');
    const lane = editor.querySelector('[data-midi-lane]')!;
    Object.defineProperty(lane, 'getBoundingClientRect', {
      value: () => ({ left: 0, top: 0, right: 400, bottom: 1_536, width: 400, height: 1_536 }),
    });

    fireEvent.doubleClick(lane, { clientX: 100, clientY: 804 });

    await waitFor(() => expect(api.calls).toContain('addMidiNote'));
    const noteOn = sent.find((message) => message.bytes[0] === 0x90);
    expect(noteOn?.trackId).toBe('track:audition');
    expect(noteOn?.bytes).toEqual([0x90, 60, 96]);
  });

  it('shows overlapping notes from other tracks behind the active clip', async () => {
    const session = defaultSession();
    for (const [trackId, name] of [
      ['track:melody', 'Melody'],
      ['track:chords', 'Chords'],
    ] as const) {
      session.arrangement.tracks.push({
        externalAudioSourceTrackIds: [],
        panLaw: 'equalPower' as const,
        id: asTrackId(trackId),
        name,
        kind: 'instrument',
        gainDb: 0,
        pan: 0,
        effects: [],
      });
    }
    session.arrangement.midiClips.push(
      {
        instrumentControlEvents: [],
        id: asClipId('clip:melody'),
        name: 'Melody Clip',
        trackId: asTrackId('track:melody'),
        startTick: 600,
        durationTicks: 1_920,
        notes: [],
        events: [],
        muted: false,
        loopEnabled: false,
      },
      {
        instrumentControlEvents: [],
        id: asClipId('clip:chords'),
        name: 'Chords Clip',
        trackId: asTrackId('track:chords'),
        startTick: 0,
        durationTicks: 1_920,
        notes: [
          {
            id: 'note:chords',
            note: 64,
            startTick: 480,
            durationTicks: 240,
            velocity: 80,
            channel: 0,
          },
        ],
        events: [],
        muted: false,
        loopEnabled: false,
      },
    );
    const api = createFakeNativeApi({ bootstrapState: { canonical: canonicalState(session) } });
    const { container } = renderWorkspace(api, { session });
    fireEvent.doubleClick(container.querySelector('[data-clip-id="clip:melody"]')!);
    const editor = await screen.findByLabelText('MIDI Editor');

    expect(editor.querySelector('[data-note-id]')).toBeNull();
    const ghost = editor.querySelector<HTMLElement>('[data-ghost-note-id]')!;
    expect(Number.parseFloat(ghost.style.left)).toBe(0);
    expect(Number.parseFloat(ghost.style.width)).toBeCloseTo(120 * 0.18);
    expect(editor.querySelector('[data-ghost-note-id]')?.getAttribute('style')).toContain(
      `--ghost-color: ${TRACK_COLOR_PALETTE[1]}`,
    );

    fireEvent.click(within(editor).getByRole('button', { name: 'Reference notes' }));
    expect(editor.querySelector('[data-ghost-note-id]')).toBeNull();
  });

  it('previews a dragged note group until the canonical update lands', async () => {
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
    session.arrangement.midiClips.push({
      instrumentControlEvents: [],
      id: asClipId('clip:midi-group'),
      name: 'MIDI Group',
      trackId: asTrackId('track:instrument'),
      startTick: 0,
      durationTicks: 1_920,
      notes: [
        {
          id: 'note:group-a',
          note: 60,
          startTick: 0,
          durationTicks: 240,
          velocity: 96,
          channel: 0,
        },
        {
          id: 'note:group-b',
          note: 64,
          startTick: 480,
          durationTicks: 240,
          velocity: 96,
          channel: 0,
        },
      ],
      events: [],
      muted: false,
      loopEnabled: false,
    });
    const api = createFakeNativeApi({ bootstrapState: { canonical: canonicalState(session) } });
    const originalUpdateMidiNotes = api.updateMidiNotes.bind(api);
    let releaseUpdate!: () => void;
    api.updateMidiNotes = (...args) => {
      const canonical = originalUpdateMidiNotes(...args);
      return new Promise<ArrangementMutationResult>((resolve) => {
        releaseUpdate = () => {
          void canonical.then((next) =>
            resolve({
              ...next,
              canonical: {
                ...next.canonical,
                session: {
                  ...next.canonical.session,
                  arrangement: {
                    ...next.canonical.session.arrangement,
                    midiClips: next.canonical.session.arrangement.midiClips.map((clip) =>
                      clip.id === 'clip:midi-group'
                        ? {
                            ...clip,
                            notes: clip.notes.map((note) =>
                              note.id === 'note:group-a' ? { ...note, startTick: 120 } : note,
                            ),
                          }
                        : clip,
                    ),
                  },
                },
              },
            }),
          );
        };
      });
    };
    const { container } = renderWorkspace(api, { session });

    fireEvent.doubleClick(container.querySelector('[data-clip-id="clip:midi-group"]')!);
    const editor = await screen.findByLabelText('MIDI Editor');
    const lane = editor.querySelector('div[class*="laneViewport"] div[class*="lane_"]')!;
    Object.defineProperty(lane, 'getBoundingClientRect', {
      value: () => ({ left: 0, top: 0, right: 400, bottom: 1_536, width: 400, height: 1_536 }),
    });
    const first = editor.querySelector('[data-note-id="note:group-a"]')! as HTMLElement;
    const second = editor.querySelector('[data-note-id="note:group-b"]')! as HTMLElement;
    fireEvent.click(first);
    fireEvent.click(second, { ctrlKey: true });

    fireEvent.pointerDown(first, { clientX: 100, clientY: 804, pointerId: 1 });
    fireEvent.pointerMove(window, { clientX: 148, clientY: 792, pointerId: 1 });
    expect(Number.parseFloat(first.style.left)).toBeCloseTo(43.2);
    expect(Number.parseFloat(second.style.left)).toBeCloseTo(129.6);
    expect(second.style.top).toBe('744px');

    fireEvent.pointerUp(window, { clientX: 148, clientY: 792, pointerId: 1 });
    expect(api.calls).toContain('updateMidiNotes');
    expect(Number.parseFloat(first.style.left)).toBeCloseTo(43.2);
    expect(Number.parseFloat(second.style.left)).toBeCloseTo(129.6);
    expect(screen.queryByRole('alert')).not.toBeInTheDocument();

    releaseUpdate();
    await waitFor(() => expect(Number.parseFloat(first.style.left)).toBeCloseTo(21.6));
  });

  it('commits a velocity lane drag once and previews the active instrument', async () => {
    const session = defaultSession();
    session.arrangement.tracks.push({
      externalAudioSourceTrackIds: [],
      panLaw: 'equalPower' as const,
      id: asTrackId('track:velocity'),
      name: 'Velocity Track',
      kind: 'instrument',
      gainDb: 0,
      pan: 0,
      instrument: {
        id: asDeviceId('device:velocity'),
        name: 'Fake Synth',
        bypassed: false,
        midi: { transposeSemitones: 0, playableNotes: null, keyswitches: [] },
        source: {
          type: 'vst3',
          path: 'C:\\Plugins\\FakeSynth.vst3',
          parameterValues: [],
          disabledPlaceholder: false,
        },
      },
      effects: [],
    });
    session.arrangement.midiClips.push({
      instrumentControlEvents: [],
      id: asClipId('clip:velocity'),
      name: 'Velocity Clip',
      trackId: asTrackId('track:velocity'),
      startTick: 960,
      durationTicks: 1_920,
      notes: [
        {
          id: 'note:velocity',
          note: 60,
          startTick: 0,
          durationTicks: 240,
          velocity: 64,
          channel: 0,
        },
        {
          id: 'note:velocity-secondary',
          note: 64,
          startTick: 480,
          durationTicks: 240,
          velocity: 80,
          channel: 0,
        },
      ],
      events: [],
      muted: false,
      loopEnabled: false,
    });
    const api = createFakeNativeApi({ bootstrapState: { canonical: canonicalState(session) } });
    const committedSession: CreativeSession = {
      ...session,
      arrangement: {
        ...session.arrangement,
        midiClips: session.arrangement.midiClips.map((clip) =>
          clip.id === 'clip:velocity'
            ? {
                ...clip,
                notes: clip.notes.map((note) =>
                  note.id === 'note:velocity'
                    ? { ...note, velocity: 76 }
                    : note.id === 'note:velocity-secondary'
                      ? { ...note, velocity: 92 }
                      : note,
                ),
              }
            : clip,
        ),
      },
    };
    let resolveUpdate!: (next: ArrangementMutationResult) => void;
    const pendingUpdate = new Promise<ArrangementMutationResult>((resolve) => {
      resolveUpdate = resolve;
    });
    let updateArgs: Parameters<FakeNativeApi['updateMidiNotes']> | undefined;
    api.updateMidiNotes = async (...args) => {
      updateArgs = args;
      api.calls.push('updateMidiNotes');
      return pendingUpdate;
    };
    const { container } = renderWorkspace(api, { session });

    fireEvent.doubleClick(container.querySelector('[data-clip-id="clip:velocity"]')!);
    const velocityLane = await screen.findByLabelText('MIDI Editor');
    const lane = velocityLane.querySelector('[data-velocity-lane]') as HTMLElement;
    Object.defineProperty(lane, 'getBoundingClientRect', {
      value: () => ({ left: 0, top: 0, width: 400, height: 88, right: 400, bottom: 88 }),
    });
    const bar = lane.querySelector('[data-velocity-note-id="note:velocity"]') as HTMLElement;
    const secondaryBar = lane.querySelector(
      '[data-velocity-note-id="note:velocity-secondary"]',
    ) as HTMLElement;
    fireEvent.click(velocityLane.querySelector('[data-note-id="note:velocity"]')!);
    fireEvent.click(velocityLane.querySelector('[data-note-id="note:velocity-secondary"]')!, {
      ctrlKey: true,
    });

    fireEvent.pointerDown(bar, { pointerId: 1, clientY: 40 });
    expect(bar).toHaveAttribute('aria-label', 'C4 velocity 64');
    expect(secondaryBar).toHaveAttribute('aria-label', 'E4 velocity 80');
    fireEvent.pointerUp(window, { pointerId: 1, clientY: 40 });
    expect(api.calls).not.toContain('updateMidiNotes');

    fireEvent.pointerDown(bar, { pointerId: 1, clientY: 40 });
    expect(bar).toHaveAttribute('aria-label', 'C4 velocity 64');
    expect(secondaryBar).toHaveAttribute('aria-label', 'E4 velocity 80');
    fireEvent.pointerMove(window, { pointerId: 1, clientY: 32 });
    expect(bar).toHaveAttribute('aria-label', 'C4 velocity 76');
    expect(secondaryBar).toHaveAttribute('aria-label', 'E4 velocity 92');
    fireEvent.pointerUp(window, { pointerId: 1, clientY: 32 });

    await waitFor(() => expect(api.calls).toContain('updateMidiNotes'));
    expect(api.calls.filter((call) => call === 'updateMidiNotes')).toHaveLength(1);
    expect(updateArgs?.[1].map((update) => update.patch.velocity)).toEqual([76, 92]);
    expect(bar).toHaveAttribute('aria-label', 'C4 velocity 76');
    expect(secondaryBar).toHaveAttribute('aria-label', 'E4 velocity 92');

    resolveUpdate(api.mutationResult(committedSession));
    await waitFor(() => expect(bar).toHaveAttribute('aria-label', 'C4 velocity 76'));

    const pianoKey = velocityLane.querySelector('[data-piano-key="60"]') as HTMLElement;
    fireEvent.pointerDown(pianoKey, { pointerId: 2 });
    fireEvent.pointerUp(pianoKey, { pointerId: 2 });
    expect(api.calls.filter((call) => call === 'sendMidiToTrack')).toHaveLength(2);
  });

  it('highlights changed notes and renders dashed before-notes when a History group is active', async () => {
    // Arrange
    const entries = [
      { number: 1, createdAtMs: 1000, origin: 'person' as const, action: 'edit' },
      { number: 2, createdAtMs: 2000, origin: 'agent' as const, action: 'edit' },
    ];
    const clip: MidiClip = {
      ...midiClip('clip:1', 3840),
      notes: [
        {
          id: 'note:added',
          note: 60,
          startTick: 240,
          durationTicks: 480,
          velocity: 96,
          channel: 0,
        },
        {
          id: 'note:untouched',
          note: 64,
          startTick: 960,
          durationTicks: 480,
          velocity: 96,
          channel: 0,
        },
      ],
    };
    const session = defaultSession();
    session.arrangement.tracks.push({
      id: asTrackId('track:1'),
      name: 'Keys',
      kind: 'instrument',
      gainDb: 0,
      pan: 0,
      externalAudioSourceTrackIds: [],
      panLaw: 'equalPower',
      effects: [],
    });
    session.arrangement.midiClips = [clip];
    const api = createFakeNativeApi({
      bootstrapState: {
        canonical: canonicalState(session, undefined, defaultHistory({ head: entries[1] })),
      },
    });
    api.setResponse('getInstrumentMidiSettings', null);
    api.setResponse('listHistory', { entries, head: 2, scoreBase: null });
    api.setResponse('diffHistory', {
      from: entries[0],
      to: entries[1],
      ppq: 960,
      changes: [
        {
          subject: {
            kind: 'note',
            trackId: 'track:1',
            before: { startTick: 3840, durationTicks: 480, pitch: 60, velocity: 96, channel: 0 },
            after: { startTick: 4080, durationTicks: 480, pitch: 60, velocity: 96, channel: 0 },
          },
          kind: 'modified',
          fields: [{ field: 'startTick', before: 3840, after: 4080 }],
          range: { startTick: 3840, endTick: 7680 },
        },
      ],
      groups: [
        {
          trackId: 'track:1',
          range: { startTick: 3840, endTick: 7680 },
          changes: [0],
          notesAdded: 0,
          notesRemoved: 0,
          notesModified: 1,
        },
      ],
    });
    const testSession = createTestSession(api, { session });
    testSession.actions.workspace.openMidiEditor(asClipId('clip:1'));
    await loadHistory(testSession);
    act(() => {
      testSession.actions.workspace.toggleLowerView('history');
      testSession.actions.history.selectGroup(0);
      testSession.actions.workspace.openMidiEditor(asClipId('clip:1'));
    });

    // Act
    renderWithSession(<MidiEditorPanel />, { api, session: testSession });

    // Assert
    await waitFor(() =>
      expect(document.querySelector('[data-note-id="note:added"]')).toHaveAttribute(
        'data-change-highlighted',
        'true',
      ),
    );
    expect(document.querySelector('[data-note-id="note:untouched"]')).not.toHaveAttribute(
      'data-change-highlighted',
    );
    expect(document.querySelectorAll('[data-change-before-note]')).toHaveLength(1);
  });
});
