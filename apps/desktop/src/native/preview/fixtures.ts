import type {
  CanonicalState,
  CreativeSession,
  HistoryState,
  ProjectState,
  WorkState,
} from '@/model/generated';

/** Creates the canonical state used by browser fixtures and fallback paths. */
export function canonicalState(
  session: CreativeSession,
  work: WorkState = defaultWork(session.arrangement.timebase.ppq),
  history: HistoryState = defaultHistory(),
): CanonicalState {
  return {
    projectId: defaultProjectState().activeProjectId,
    session,
    work,
    sequence: 0,
    history,
  };
}

/** History of a Project whose only revision is the head. */
export function defaultHistory(overrides: Partial<HistoryState> = {}): HistoryState {
  return {
    canUndo: false,
    canRedo: false,
    head: { number: 1, createdAtMs: 0, origin: 'person', action: 'project.create' },
    scoreBase: null,
    unreflected: false,
    ...overrides,
  };
}

/** Minimal canonical session used by browser preview and native fallback paths. */
export function defaultSession(): CreativeSession {
  return {
    sessionId: 'session-browser-preview',
    updatedAtMs: Date.now(),
    projectName: null,
    arrangement: {
      mixer: { masterEffects: [], buses: [], sends: [], sidechainSends: [] },
      revision: 0,
      timebase: {
        ppq: 960,
        tempoChanges: [{ tick: 0, bpm: 120 }],
        timeSignatureChanges: [{ tick: 0, numerator: 4, denominator: 4 }],
      },
      tracks: [],
      audioClips: [],
      midiClips: [],
      automationLanes: [],
      regions: [],
      harmonyEvents: [],
      recordingSessions: [],
      recordingPasses: [],
      takes: [],
    },
    settings: {
      masterDb: 0,
      mixdown: { musicalEndTick: 0, fadeOutSeconds: 0, mastering: null },
    },
  };
}

/** Work state of a song that has not been edited. */
export function defaultWork(ppq = 960): WorkState {
  return {
    ppq,
    loopRange: { enabled: false, startTick: 0, endTick: 0 },
    loopEnabled: false,
    markers: [],
    countInBeats: 0,
    metronomeEnabled: false,
    metronomeSound: 'beep',
    note: '',
    render: { tailSeconds: 0, sampleRate: null, blockSize: null },
    tracks: {},
    buses: {},
  };
}

export function defaultProjectState(): ProjectState {
  return {
    activeProjectId: '01900000-0000-7000-8000-000000000001',
    projects: [
      {
        projectId: '01900000-0000-7000-8000-000000000001',
        name: 'Untitled Project',
        updatedAtMs: Date.now(),
        error: null,
      },
    ],
  };
}
