import type { ArrangementMutationResult, ClipId } from '@/model/generated';
import type { MidiNoteInput, MidiNotePatch, MidiNoteUpdate } from '@/model/generated';
import type { HostBridge } from '@/native/invoke';

export interface MidiNoteApi {
  addMidiNote(
    clipId: ClipId,
    startTick: number,
    pitch: number,
    durationTicks: number,
    velocity: number,
    channel: number,
  ): Promise<ArrangementMutationResult>;
  insertMidiNotes(clipId: ClipId, notes: MidiNoteInput[]): Promise<ArrangementMutationResult>;
  updateMidiNote(
    clipId: ClipId,
    noteId: string,
    patch: MidiNotePatch,
  ): Promise<ArrangementMutationResult>;
  updateMidiNotes(clipId: ClipId, updates: MidiNoteUpdate[]): Promise<ArrangementMutationResult>;
  removeMidiNote(clipId: ClipId, noteId: string): Promise<ArrangementMutationResult>;
  removeMidiNotes(clipId: ClipId, noteIds: string[]): Promise<ArrangementMutationResult>;
  quantizeMidiNotes(
    clipId: ClipId,
    noteIds: string[],
    gridTicks: number,
  ): Promise<ArrangementMutationResult>;
  transformMidiNotes(
    clipId: ClipId,
    noteIds: string[],
    transposeSemitones: number,
    velocityOffset: number,
  ): Promise<ArrangementMutationResult>;
  duplicateMidiNotes(
    clipId: ClipId,
    noteIds: string[],
    offsetTicks: number,
  ): Promise<ArrangementMutationResult>;
}

export function createMidiNoteApi(bridge: HostBridge): MidiNoteApi {
  async function addMidiNote(
    clipId: ClipId,
    startTick: number,
    pitch: number,
    durationTicks: number,
    velocity: number,
    channel: number,
  ): Promise<ArrangementMutationResult> {
    return bridge.dispatchControl({
      command: 'clip.midi.note.add',
      params: { clipId, startTick, pitch, durationTicks, velocity, channel },
    });
  }

  async function insertMidiNotes(
    clipId: ClipId,
    notes: MidiNoteInput[],
  ): Promise<ArrangementMutationResult> {
    return bridge.dispatchControl({ command: 'clip.midi.note.insert', params: { clipId, notes } });
  }

  async function updateMidiNote(
    clipId: ClipId,
    noteId: string,
    patch: MidiNotePatch,
  ): Promise<ArrangementMutationResult> {
    return bridge.dispatchControl({
      command: 'clip.midi.note.update',
      params: { clipId, noteId, patch },
    });
  }

  async function updateMidiNotes(
    clipId: ClipId,
    updates: MidiNoteUpdate[],
  ): Promise<ArrangementMutationResult> {
    return bridge.dispatchControl({
      command: 'clip.midi.note.update-many',
      params: { clipId, updates },
    });
  }

  async function removeMidiNote(
    clipId: ClipId,
    noteId: string,
  ): Promise<ArrangementMutationResult> {
    return bridge.dispatchControl({ command: 'music.note.remove', params: { clipId, noteId } });
  }

  async function removeMidiNotes(
    clipId: ClipId,
    noteIds: string[],
  ): Promise<ArrangementMutationResult> {
    return bridge.dispatchControl({
      command: 'clip.midi.note.remove-many',
      params: { clipId, noteIds },
    });
  }

  async function quantizeMidiNotes(
    clipId: ClipId,
    noteIds: string[],
    gridTicks: number,
  ): Promise<ArrangementMutationResult> {
    return bridge.dispatchControl({
      command: 'clip.midi.note.quantize',
      params: { clipId, noteIds, gridTicks },
    });
  }

  async function transformMidiNotes(
    clipId: ClipId,
    noteIds: string[],
    transposeSemitones: number,
    velocityOffset: number,
  ): Promise<ArrangementMutationResult> {
    return bridge.dispatchControl({
      command: 'clip.midi.note.transform',
      params: { clipId, noteIds, transposeSemitones, velocityOffset },
    });
  }

  async function duplicateMidiNotes(
    clipId: ClipId,
    noteIds: string[],
    offsetTicks: number,
  ): Promise<ArrangementMutationResult> {
    return bridge.dispatchControl({
      command: 'clip.midi.note.duplicate',
      params: { clipId, noteIds, offsetTicks },
    });
  }

  return {
    addMidiNote,
    insertMidiNotes,
    updateMidiNote,
    updateMidiNotes,
    removeMidiNote,
    removeMidiNotes,
    quantizeMidiNotes,
    transformMidiNotes,
    duplicateMidiNotes,
  };
}
