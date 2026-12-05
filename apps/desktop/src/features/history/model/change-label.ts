import { timelineObjectEndTick } from '@/model/clip-time';
import type {
  ChangeGroup,
  CreativeSession,
  FieldChange,
  HistoryDiff,
  LocatedChange,
  ProjectTimebase,
  TempoChange,
  TickRange,
  TimeSignatureChange,
} from '@/model/generated';
import { formatPan } from '@/model/mix';
import { tickToBarBeat } from '@/model/timebase';

interface FieldSpec {
  label: string;
  unit?: string;
  format?: (value: unknown) => string;
}

function formatNumber(value: number): string {
  const rounded = Number(value.toFixed(1));
  if (Object.is(rounded, -0)) return '0';
  return rounded < 0 ? `−${Math.abs(rounded)}` : String(rounded);
}

function formatScalar(value: unknown): string {
  if (typeof value === 'number') return formatNumber(value);
  if (typeof value === 'boolean') return value ? 'On' : 'Off';
  if (typeof value === 'string') return value;
  if (value === null || value === undefined) return 'None';
  return JSON.stringify(value);
}

function formatPanValue(value: unknown): string {
  return typeof value === 'number' ? formatPan(value) : formatScalar(value);
}

function formatSecondsValue(value: unknown): string {
  return typeof value === 'number' ? formatNumber(value) : formatScalar(value);
}

const FIELD_SPECS: Record<string, FieldSpec> = {
  gainDb: { label: 'Gain', unit: 'dB' },
  masterDb: { label: 'Master gain', unit: 'dB' },
  levelDb: { label: 'Level', unit: 'dB' },
  pan: { label: 'Pan', format: formatPanValue },
  panLaw: { label: 'Pan law' },
  name: { label: 'Name' },
  projectName: { label: 'Project name' },
  kind: { label: 'Kind' },
  outputBusId: { label: 'Output' },
  returnBusId: { label: 'Return bus' },
  enabled: { label: 'Enabled' },
  muted: { label: 'Muted' },
  loopEnabled: { label: 'Loop' },
  bypassed: { label: 'Bypassed' },
  startTick: { label: 'Start' },
  endTick: { label: 'End' },
  durationTicks: { label: 'Duration' },
  fadeOutSeconds: { label: 'Fade out', unit: 's', format: formatSecondsValue },
  musicalEndTick: { label: 'Mixdown end' },
  mastering: { label: 'Mastering' },
  scoreInstrument: { label: 'Score instrument' },
  ppq: { label: 'PPQ' },
  interpolation: { label: 'Interpolation' },
  points: { label: 'Points' },
};

export function rescaleTick(tick: number, fromPpq: number, toPpq: number): number {
  if (fromPpq <= 0 || fromPpq === toPpq) return tick;
  return Math.round((tick * toPpq) / fromPpq);
}

/** Computes the song end tick in `session`'s timebase, matching `entire_arrangement_end_tick`. */
export function sessionEndTick(session: CreativeSession): number {
  const { arrangement, settings } = session;
  let end = settings.mixdown.musicalEndTick;
  for (const clip of arrangement.audioClips) {
    end = Math.max(end, timelineObjectEndTick(clip, arrangement.timebase));
  }
  for (const clip of arrangement.midiClips) {
    end = Math.max(end, clip.startTick + clip.durationTicks);
  }
  return end;
}

/** Formats a bar-aligned `TickRange` as `Bar a`, `Bars a–b`, or `Bars a–end`. */
export function formatBarRange(
  range: TickRange,
  timebase: ProjectTimebase,
  options?: { diffPpq?: number; songEndTick?: number },
): string {
  const diffPpq = options?.diffPpq ?? timebase.ppq;
  const startTick = rescaleTick(range.startTick, diffPpq, timebase.ppq);
  const endTick = rescaleTick(range.endTick, diffPpq, timebase.ppq);
  const startBar = tickToBarBeat(startTick, timebase).bar;
  const lastTick = Math.max(startTick, endTick - 1);
  const endBar = tickToBarBeat(lastTick, timebase).bar;
  const songEnd = options?.songEndTick ?? 0;
  if (songEnd > 0 && endTick >= songEnd && startTick < songEnd) {
    return `Bars ${startBar}–end`;
  }
  return startBar === endBar ? `Bar ${startBar}` : `Bars ${startBar}–${endBar}`;
}

function trackName(trackId: string, diff: HistoryDiff, session: CreativeSession): string {
  const current = session.arrangement.tracks.find((track) => track.id === trackId);
  if (current) return current.name;
  for (const change of diff.changes) {
    if (change.subject.kind === 'track' && change.subject.trackId === trackId) {
      return change.subject.name;
    }
  }
  return trackId;
}

function busName(busId: string, diff: HistoryDiff, session: CreativeSession): string {
  const current = session.arrangement.mixer.buses.find((bus) => bus.id === busId);
  if (current) return current.name;
  for (const change of diff.changes) {
    if (change.subject.kind === 'bus' && change.subject.busId === busId) {
      return change.subject.name;
    }
  }
  return busId;
}

function automationSubjectLabel(
  target: string,
  diff: HistoryDiff,
  session: CreativeSession,
): string {
  const [kind, ownerId] = target.split('/');
  if (kind === 'trackMix' && ownerId) return trackName(ownerId, diff, session);
  if (kind === 'busMix' && ownerId) return busName(ownerId, diff, session);
  if (kind === 'masterGain') return 'Master';
  return 'Automation';
}

/** Returns the display label for the track or subject column of a `ChangeGroup`. */
export function formatGroupSubject(
  group: ChangeGroup,
  diff: HistoryDiff,
  session: CreativeSession,
): string {
  if (group.trackId !== null) {
    return trackName(group.trackId, diff, session);
  }
  const primary = diff.changes[group.changes[0]];
  if (!primary) return 'Project';
  const { subject } = primary;
  switch (subject.kind) {
    case 'project':
      return primary.fields.length === 1 && primary.fields[0].field === 'masterDb'
        ? 'Master'
        : 'Project';
    case 'timebase': {
      const hasTempo = primary.fields.some((field) => field.field === 'tempoChanges');
      const hasMeter = primary.fields.some((field) => field.field === 'timeSignatureChanges');
      const hasPpq = primary.fields.some((field) => field.field === 'ppq');
      if (hasTempo && !hasMeter && !hasPpq) return 'Tempo';
      if (hasMeter && !hasTempo && !hasPpq) return 'Meter';
      return 'Timebase';
    }
    case 'region':
      return subject.name || 'Region';
    case 'harmony':
      return 'Harmony';
    case 'track':
      return subject.name || 'Track';
    case 'device':
      if (subject.owner.kind === 'bus') return busName(subject.owner.busId, diff, session);
      if (subject.owner.kind === 'master') return 'Master';
      return subject.name || 'Device';
    case 'bus':
      return subject.name || 'Bus';
    case 'send':
      return 'Send';
    case 'sidechain':
      return 'Sidechain';
    case 'automation':
      return automationSubjectLabel(subject.target, diff, session);
    case 'midiClip':
    case 'note':
    case 'midiEvent':
    case 'audioClip':
      return trackName(subject.trackId, diff, session);
  }
}

function activeBpmAt(changes: TempoChange[], tick: number): number | null {
  let active: number | null = null;
  for (const change of changes) {
    if (change.tick <= tick) active = change.bpm;
  }
  return active;
}

function summarizeTempoChanges(before: unknown, after: unknown): string {
  if (!Array.isArray(before) || !Array.isArray(after)) return 'Tempo changed';
  const prev = before as TempoChange[];
  const next = after as TempoChange[];
  const ticks = [...new Set([...prev.map((c) => c.tick), ...next.map((c) => c.tick)])].sort(
    (a, b) => a - b,
  );
  const changedTicks = ticks.filter((tick) => {
    const a = prev.find((item) => item.tick === tick)?.bpm;
    const b = next.find((item) => item.tick === tick)?.bpm;
    return a !== b;
  });
  if (changedTicks.length === 1) {
    const tick = changedTicks[0];
    const fromBpm = activeBpmAt(prev, tick);
    const toBpm = activeBpmAt(next, tick);
    if (fromBpm !== null && toBpm !== null) {
      return `${formatNumber(fromBpm)} → ${formatNumber(toBpm)} BPM`;
    }
  }
  return 'Tempo map changed';
}

function activeMeterAt(changes: TimeSignatureChange[], tick: number): TimeSignatureChange | null {
  let active: TimeSignatureChange | null = null;
  for (const change of changes) {
    if (change.tick <= tick) active = change;
  }
  return active;
}

function summarizeMeterChanges(before: unknown, after: unknown): string {
  if (!Array.isArray(before) || !Array.isArray(after)) return 'Meter changed';
  const prev = before as TimeSignatureChange[];
  const next = after as TimeSignatureChange[];
  const ticks = [...new Set([...prev.map((c) => c.tick), ...next.map((c) => c.tick)])].sort(
    (a, b) => a - b,
  );
  const changedTicks = ticks.filter((tick) => {
    const a = prev.find((item) => item.tick === tick);
    const b = next.find((item) => item.tick === tick);
    return a?.numerator !== b?.numerator || a?.denominator !== b?.denominator;
  });
  if (changedTicks.length === 1) {
    const tick = changedTicks[0];
    const fromMeter = activeMeterAt(prev, tick);
    const toMeter = activeMeterAt(next, tick);
    if (fromMeter && toMeter) {
      return `${fromMeter.numerator}/${fromMeter.denominator} → ${toMeter.numerator}/${toMeter.denominator}`;
    }
  }
  return 'Meter map changed';
}

function formatFieldChange(field: FieldChange): string {
  if (field.field === 'tempoChanges') {
    return summarizeTempoChanges(field.before, field.after);
  }
  if (field.field === 'timeSignatureChanges') {
    return summarizeMeterChanges(field.before, field.after);
  }
  if (field.field === 'points') {
    return 'Automation edited';
  }
  const spec = FIELD_SPECS[field.field];
  const label = spec?.label ?? field.field;
  const format = spec?.format ?? formatScalar;
  const unitSuffix = spec?.unit ? ` ${spec.unit}` : '';

  if (field.field === 'muted') {
    return field.after === true ? 'Muted' : 'Unmuted';
  }
  if (field.field === 'loopEnabled') {
    return field.after === true ? 'Loop enabled' : 'Loop disabled';
  }
  if (field.field === 'enabled') {
    return field.after === true ? 'Enabled' : 'Disabled';
  }
  if (field.before === null || field.before === undefined) {
    if (field.after === null || field.after === undefined) return `${label} changed`;
    return `${label} ${format(field.after)}${unitSuffix}`;
  }
  if (field.after === null || field.after === undefined) {
    return `${label} cleared`;
  }
  return `${label} ${format(field.before)} → ${format(field.after)}${unitSuffix}`;
}

function isTrackInstrumentDevice(
  subject: Extract<LocatedChange['subject'], { kind: 'device' }>,
  session: CreativeSession,
): boolean {
  if (subject.owner.kind !== 'track') return false;
  const trackId = subject.owner.trackId;
  const track = session.arrangement.tracks.find((item) => item.id === trackId);
  if (track?.instrument?.id === subject.deviceId) return true;
  return subject.deviceId.includes('instrument');
}

function formatDeviceChange(change: LocatedChange, session: CreativeSession): string {
  if (change.subject.kind !== 'device') return '';
  const { subject, kind, fields } = change;
  const isInstrument = isTrackInstrumentDevice(subject, session);
  const deviceLabel = isInstrument ? 'Instrument' : subject.name || 'Effect';

  if (kind === 'added') {
    return isInstrument ? `Instrument added (${subject.name})` : `${deviceLabel} added`;
  }
  if (kind === 'removed') {
    return isInstrument ? `Instrument removed (${subject.name})` : `${deviceLabel} removed`;
  }
  if (fields.some((field) => field.field === 'kind' || field.field === 'identifier')) {
    return isInstrument ? 'Instrument replaced' : `${deviceLabel} replaced`;
  }
  if (fields.length === 1 && fields[0].field === 'bypassed') {
    return fields[0].after === true ? `${deviceLabel} bypassed` : `${deviceLabel} enabled`;
  }
  if (fields.length === 1 && fields[0].field === 'parameterValues') {
    return `${deviceLabel} parameters changed`;
  }
  if (fields.length === 1 && fields[0].field === 'state') {
    return `${deviceLabel} state changed`;
  }
  return `${deviceLabel} updated`;
}

function formatSingleChange(change: LocatedChange, session: CreativeSession): string {
  const { subject, kind, fields } = change;
  if (subject.kind === 'device') {
    return formatDeviceChange(change, session);
  }
  if (kind === 'added') {
    switch (subject.kind) {
      case 'track':
        return 'Track added';
      case 'bus':
        return 'Bus added';
      case 'region':
        return 'Region added';
      case 'harmony':
        return 'Chord added';
      case 'send':
        return 'Send added';
      case 'sidechain':
        return 'Sidechain added';
      case 'midiClip':
        return subject.name ? `Clip "${subject.name}" added` : 'Clip added';
      case 'audioClip':
        return subject.name ? `Audio clip "${subject.name}" added` : 'Audio clip added';
      case 'automation':
        return 'Automation added';
      case 'midiEvent':
        return 'MIDI event added';
      default:
        return 'Added';
    }
  }
  if (kind === 'removed') {
    switch (subject.kind) {
      case 'track':
        return 'Track removed';
      case 'bus':
        return 'Bus removed';
      case 'region':
        return 'Region removed';
      case 'harmony':
        return 'Chord removed';
      case 'send':
        return 'Send removed';
      case 'sidechain':
        return 'Sidechain removed';
      case 'midiClip':
        return subject.name ? `Clip "${subject.name}" removed` : 'Clip removed';
      case 'audioClip':
        return subject.name ? `Audio clip "${subject.name}" removed` : 'Audio clip removed';
      case 'automation':
        return 'Automation removed';
      case 'midiEvent':
        return 'MIDI event removed';
      default:
        return 'Removed';
    }
  }

  if (fields.length === 0) return 'Changed';
  const formatted = fields.slice(0, 2).map(formatFieldChange);
  return fields.length > 2
    ? `${formatted.join(', ')}, +${fields.length - 2}`
    : formatted.join(', ');
}

/** Returns the human-readable change summary for a `ChangeGroup`. */
export function formatGroupSummary(
  group: ChangeGroup,
  diff: HistoryDiff,
  session: CreativeSession,
): string {
  const noteParts: string[] = [];
  if (group.notesAdded > 0) noteParts.push(`${group.notesAdded} added`);
  if (group.notesRemoved > 0) noteParts.push(`${group.notesRemoved} removed`);
  if (group.notesModified > 0) noteParts.push(`${group.notesModified} changed`);
  if (noteParts.length > 0) return noteParts.join(', ');

  const changes = group.changes
    .map((index) => diff.changes[index])
    .filter((change): change is LocatedChange => change !== undefined);
  if (changes.length === 0) return 'Changed';
  if (changes.length === 1) return formatSingleChange(changes[0], session);

  const eventCount = changes.filter((change) => change.subject.kind === 'midiEvent').length;
  if (eventCount === changes.length) {
    return `${eventCount} MIDI events changed`;
  }
  return formatSingleChange(changes[0], session);
}
