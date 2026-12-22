// @vitest-environment jsdom

import { act, renderHook, waitFor } from '@testing-library/react';
import { useEffect, useState } from 'react';
import { useStore } from 'zustand';
import { selectProjectState, selectSession } from '@/session/mirror/selectors';
import { bindSessionRuntime } from '@/session/runtime';
import { createTestSession, type TestSessionSeed } from '@/test/support/session-provider';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { defaultHistory, defaultSession, defaultWork } from '@/native/preview/fixtures';
import { NativeCommandError } from '@/native/invoke';
import { createFakeNativeApi, type FakeNativeApi } from '@/test/support/fake-native-api';
import type { ProjectActivationResult } from '@/model/generated';
import {
  openProjectPackage,
  saveProjectPackage,
  openScoreYaml,
  openScoreInstrumentDefinition,
} from '@/native/dialog';
import { notify } from '@/shared/notify';

const openProjectPackageMock = vi.mocked(openProjectPackage);
const saveProjectPackageMock = vi.mocked(saveProjectPackage);

vi.mock('@/native/dialog', () => ({
  openProjectPackage: vi.fn(),
  openScoreYaml: vi.fn(),
  openScoreInstrumentDefinition: vi.fn(),
  saveProjectPackage: vi.fn(),
}));

function activation(projectId: string): ProjectActivationResult {
  return {
    projectState: {
      activeProjectId: projectId,
      projects: [{ projectId, name: 'Next', updatedAtMs: 1, error: null }],
    },
    canonical: {
      projectId,
      session: { ...defaultSession(), projectName: 'Next' },
      work: defaultWork(),
      sequence: 1,
      history: defaultHistory(),
    },
    recovered: false,
  };
}

function useTestProject(api: FakeNativeApi, seed?: TestSessionSeed) {
  const [session] = useState(() => createTestSession(api, seed));
  useEffect(() => bindSessionRuntime(session), [session]);
  const mirror = useStore(session.store, (state) => state.mirror);
  const { project } = session.actions;
  return {
    openProject: project.open,
    createProject: project.create,
    deleteProject: project.delete,
    importProject: project.importPackage,
    importScore: project.importScore,
    exportProject: project.exportPackage,
    projectSwitching: mirror.projectSwitching,
    projectError: mirror.projectError,
    session: selectSession(mirror),
    projectState: selectProjectState(mirror),
    applyProjectActivation: (activation: ProjectActivationResult) =>
      session.store.dispatchHostEvent({ type: 'projectActivated', activation }),
  };
}

describe('project', () => {
  beforeEach(() => {
    openProjectPackageMock.mockResolvedValue(null);
    saveProjectPackageMock.mockResolvedValue(null);
  });

  afterEach(() => {
    delete (window as Window & { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__;
    vi.restoreAllMocks();
  });

  it('accepts an activation event before the matching command response', async () => {
    const api = createFakeNativeApi();
    const next = activation('01900000-0000-7000-8000-000000000002');
    let resolveOpen!: (value: ProjectActivationResult) => void;
    api.setResponse(
      'openProject',
      () => new Promise<ProjectActivationResult>((resolve) => (resolveOpen = resolve)),
    );
    const { result } = renderHook(() => useTestProject(api));

    let opening!: Promise<ProjectActivationResult | null>;
    act(() => {
      opening = result.current.openProject(next.projectState.activeProjectId);
    });
    await waitFor(() => expect(result.current.projectSwitching).toBe(true));

    act(() => {
      result.current.applyProjectActivation(next);
      resolveOpen(next);
    });

    await act(async () => {
      await expect(opening).resolves.toEqual(next);
    });
    expect(result.current.projectSwitching).toBe(false);
    expect(result.current.session?.projectName).toBe('Next');
  });

  it('reports a Project operation failure with its label and native message', async () => {
    const api = createFakeNativeApi();
    const nativeMessage = 'audio definition schema is unsupported.';
    api.setFailure('openProject', new NativeCommandError({ message: nativeMessage }));
    api.setFailure('createProject', new NativeCommandError({ message: 'disk full' }));
    const { result } = renderHook(() => useTestProject(api));

    await act(async () => {
      await expect(
        result.current.openProject('01900000-0000-7000-8000-000000000002'),
      ).resolves.toBeNull();
    });
    expect(result.current.projectError).toBe(`Project opening failed: ${nativeMessage}`);

    await act(async () => {
      await expect(result.current.createProject()).resolves.toBeNull();
    });
    expect(result.current.projectError).toBe('Project creation failed: disk full');
  });

  it('drops a deleted Project from the list and reports a failed deletion', async () => {
    // Arrange
    const initial = createFakeNativeApi().bootstrapState.projectState;
    const activeId = initial.activeProjectId;
    const otherId = '01900000-0000-7000-8000-000000000002';
    const api = createFakeNativeApi({
      bootstrapState: {
        projectState: {
          activeProjectId: activeId,
          projects: [
            ...initial.projects,
            { projectId: otherId, name: 'Other', updatedAtMs: 1, error: null },
          ],
        },
      },
    });
    const errorSpy = vi.spyOn(notify, 'error');
    const { result } = renderHook(() => useTestProject(api));

    // Act
    await act(async () => {
      await result.current.deleteProject(otherId);
    });

    // Assert
    expect(result.current.projectState?.projects.map((project) => project.projectId)).toEqual([
      activeId,
    ]);

    // Arrange
    api.setFailure('deleteProject', new NativeCommandError({ message: 'locked' }));

    // Act
    await act(async () => {
      await expect(result.current.deleteProject(activeId)).resolves.toBeNull();
    });

    // Assert
    expect(errorSpy).toHaveBeenCalledWith('Project deletion failed', {
      cause: expect.objectContaining({ message: 'locked' }),
    });
    expect(result.current.projectState?.projects).toHaveLength(1);
  });

  it('imports a package as a new active Project without replacing the existing entry', async () => {
    Object.defineProperty(window, '__TAURI_INTERNALS__', { value: {}, configurable: true });
    const api = createFakeNativeApi();
    const existingProjectId = api.bootstrapState.projectState.activeProjectId;
    const imported = activation('01900000-0000-7000-8000-000000000003');
    imported.projectState.projects = [
      {
        projectId: existingProjectId,
        name: 'Existing Project',
        updatedAtMs: 1,
        error: null,
      },
      ...imported.projectState.projects,
    ];
    openProjectPackageMock.mockResolvedValue('D:\\Projects\\My Song.riffra');
    api.setResponse('importProject', () => imported);

    const { result } = renderHook(() => useTestProject(api));

    await act(async () => {
      await result.current.importProject();
    });

    expect(openProjectPackageMock).toHaveBeenCalledOnce();
    expect(api.calls).toContain('importProject');
    expect(result.current.projectState?.activeProjectId).toBe(
      imported.projectState.activeProjectId,
    );
    expect(result.current.projectState?.projects.map((project) => project.projectId)).toEqual([
      existingProjectId,
      imported.projectState.activeProjectId,
    ]);
  });

  it('resolves external Score definitions and activates the imported project', async () => {
    Object.defineProperty(window, '__TAURI_INTERNALS__', { value: {}, configurable: true });
    const api = createFakeNativeApi();
    const imported = activation('01900000-0000-7000-8000-000000000004');
    vi.mocked(openScoreYaml).mockResolvedValue('C:/song.score.yaml');
    vi.mocked(openScoreInstrumentDefinition).mockResolvedValue('C:/lead/definition.json');
    let requests = 0;
    api.setResponse('importScore', () => {
      if (requests++ === 0)
        throw new NativeCommandError({
          message: 'definition required',
          details: { kind: 'scoreBindingsRequired', instrumentIds: ['lead'] },
        });
      return imported;
    });
    const { result } = renderHook(() => useTestProject(api));

    await act(async () => {
      await result.current.importScore();
    });

    expect(openScoreInstrumentDefinition).toHaveBeenCalledWith('lead');
    expect(requests).toBe(2);
    expect(result.current.projectState?.activeProjectId).toBe(
      imported.projectState.activeProjectId,
    );
    expect(result.current.projectError).toBeNull();
  });

  it('reports the absolute path after a successful Project export', async () => {
    Object.defineProperty(window, '__TAURI_INTERNALS__', { value: {}, configurable: true });
    const api = createFakeNativeApi();
    const projectSession = { ...defaultSession(), projectName: 'My Song' };
    const output = 'D:\\Documents\\My Song.riffra';
    const successSpy = vi.spyOn(notify, 'success');
    saveProjectPackageMock.mockResolvedValue(output);
    api.setResponse('exportProject', () => ({
      path: output,
      sessionId: projectSession.sessionId,
      exportedAtMs: 1,
      assetCount: 0,
    }));

    const { result } = renderHook(() => useTestProject(api, { session: projectSession }));

    await act(async () => {
      await result.current.exportProject();
    });

    expect(saveProjectPackageMock).toHaveBeenCalledWith('My Song');
    expect(api.calls).toContain('exportProject');
    expect(successSpy).toHaveBeenCalledWith('Project exported', { message: output });
  });
});
