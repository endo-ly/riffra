import { ProjectBoundRegion } from '@/app/layout/ProjectBoundRegion';
import type { ReactNode } from 'react';
import type { CreativeSession, TrackId, WorkState } from '@/model/generated';
import { defaultSession } from '@/native/preview/fixtures';
import { useSessionRuntime } from '@/session/runtime';
import { EditorWorkspace } from '@/app/workspace/EditorWorkspace';
import { WorkspaceWait } from '@/app/status/WorkspaceWait';
import { PlaybackNotice } from '@/app/status/PlaybackNotice';
import { ToastStack } from '@/shared/ui/message/ToastStack';
import { asAssetId, asClipId, asTrackId } from '@/model/ids';
import type { FakeNativeApi } from './fake-native-api';
import { renderWithSession } from './session-provider';

function RuntimeBinding() {
  useSessionRuntime();
  return null;
}

interface WorkspaceRenderOptions {
  session?: CreativeSession;
  work?: WorkState;
  focusedTrackId?: TrackId | null;
}

/** Renders the Arrange workspace under a session store wired to the fake Host. */
export function renderWorkspace(api: FakeNativeApi, options: WorkspaceRenderOptions = {}) {
  return renderWithSession(
    (
      <>
        <RuntimeBinding />
        <WorkspaceWait />
        <PlaybackNotice />
        <ProjectBoundRegion>
          <EditorWorkspace onOpenMixdown={() => undefined} />
        </ProjectBoundRegion>
        <ToastStack />
      </>
    ) as ReactNode,
    {
      api,
      seed: {
        session: options.session ?? defaultSession(),
        work: options.work,
        focusedTrackId: options.focusedTrackId ?? null,
      },
    },
  );
}

/** Two Audio Tracks with one clip whose start sits between snap boundaries. */
export function offGridAudioMoveSession(): CreativeSession {
  const session = defaultSession();
  for (const [id, name] of [
    [asTrackId('track:source'), 'Source'],
    [asTrackId('track:target'), 'Target'],
  ] as const) {
    session.arrangement.tracks.push({
      externalAudioSourceTrackIds: [],
      panLaw: 'equalPower',
      id,
      name,
      kind: 'audio',
      gainDb: 0,
      pan: 0,
      effects: [],
    });
  }
  session.arrangement.audioClips.push({
    id: asClipId('clip:off-grid'),
    name: 'Off-grid clip',
    trackId: asTrackId('track:source'),
    assetId: asAssetId('asset:audio'),
    startTick: 1_100,
    sourceRange: { start: 0, end: 48_000 },
    sourceSampleRate: 48_000,
    timelineDuration: { frames: 48_000, sampleRate: 48_000 },
    gainDb: 0,
    pan: 0,
    fadeIn: { frames: 0, sampleRate: 48_000 },
    fadeOut: { frames: 0, sampleRate: 48_000 },
    loopEnabled: false,
    muted: false,
    fadeShape: 'equalPower',
    takeVariant: 'raw',
  });
  return session;
}
