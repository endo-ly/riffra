import type { ProjectActivationResult, ProjectState, ScoreRebuild } from '@/model/generated';
import {
  openProjectPackage,
  openScoreInstrumentDefinition,
  openScoreYaml,
  saveProjectPackage,
} from '@/native/dialog';
import { logNativeError, NativeCommandError } from '@/native/invoke';
import type { NativeApi } from '@/native/native-api';
import { errorText } from '@/shared/errors';
import { notify } from '@/shared/notify';
import { selectBoot, selectCanonical, selectSession } from '../mirror/selectors';
import type { HostScope } from '../mirror/types';
import type { SessionStore } from '../store';
import type { SessionCommit } from './commit';

/**
 * Runs a Score operation, asking the user at the computer for the instrument
 * definitions it reports as missing. Resolves to `null` when the user cancels
 * the choice.
 */
async function withScoreBindings<T>(
  api: NativeApi,
  operation: (bindings: Record<string, string>) => Promise<T>,
): Promise<T | null> {
  const bindings: Record<string, string> = {};
  try {
    return await operation(bindings);
  } catch (error) {
    const details = error instanceof NativeCommandError ? error.details : undefined;
    if (
      !api.atComputer ||
      typeof details !== 'object' ||
      details === null ||
      !('kind' in details) ||
      details.kind !== 'scoreBindingsRequired' ||
      !('instrumentIds' in details) ||
      !Array.isArray(details.instrumentIds)
    )
      throw error;
    for (const id of details.instrumentIds) {
      if (typeof id !== 'string') throw error;
      const definition = await openScoreInstrumentDefinition(id);
      if (!definition) return null;
      bindings[id] = definition;
    }
    return await operation(bindings);
  }
}

export function createProjectActions(api: NativeApi, store: SessionStore, commit: SessionCommit) {
  let bootstrapping: { hostScope: HostScope; promise: Promise<void> } | null = null;
  const mirror = () => store.getState().mirror;
  const sameHost = (hostScope: HostScope) => mirror().hostScope === hostScope;
  const reportError = (error: string | null) =>
    store.dispatchHostEvent({ type: 'projectErrorChanged', error });
  const acceptList = (projectState: ProjectState) =>
    store.dispatchHostEvent({ type: 'projectListChanged', projectState });

  /** Runs one Project switch; resolves to the activation once the mirror shows it. */
  const switchProject = async (
    operation: () => Promise<ProjectActivationResult | null>,
    label: string,
  ) => {
    if (mirror().projectSwitching) return null;
    const { hostScope } = mirror();
    store.dispatchHostEvent({ type: 'projectSwitchingChanged', switching: true });
    reportError(null);
    try {
      const activation = await operation();
      if (!sameHost(hostScope) || !activation) return null;
      store.dispatchHostEvent({ type: 'projectActivated', activation });
      // The activation event may have arrived before the command response.
      const applied = mirror().lastActivation;
      return applied?.projectId === activation.projectState.activeProjectId &&
        applied.sequence === activation.canonical.sequence
        ? activation
        : null;
    } catch (error) {
      if (sameHost(hostScope)) reportError(`${label} failed: ${errorText(error)}`);
      return null;
    } finally {
      if (sameHost(hostScope))
        store.dispatchHostEvent({ type: 'projectSwitchingChanged', switching: false });
    }
  };

  const reportDialogFailure = (cause: unknown) => {
    notify.error('File dialog could not open', { cause });
    return null;
  };

  return {
    bootstrap(): Promise<void> {
      const { hostScope } = mirror();
      if (bootstrapping?.hostScope === hostScope) return bootstrapping.promise;
      store.dispatchHostEvent({ type: 'bootstrapStarted' });
      const promise = Promise.resolve()
        .then(() => api.bootstrap())
        .then(
          (boot) => {
            if (sameHost(hostScope)) store.dispatchHostEvent({ type: 'bootstrapped', boot });
          },
          (error: unknown) => {
            if (!sameHost(hostScope)) return;
            logNativeError('bootstrap')(error);
            store.dispatchHostEvent({ type: 'bootstrapFailed', message: errorText(error) });
          },
        )
        .finally(() => {
          if (bootstrapping?.promise === promise) bootstrapping = null;
        });
      bootstrapping = { hostScope, promise };
      return promise;
    },
    async refreshList() {
      const { hostScope } = mirror();
      try {
        const next = await api.listProjects();
        if (sameHost(hostScope)) acceptList(next);
        return next;
      } catch (error) {
        if (sameHost(hostScope)) reportError(`Project list refresh failed: ${errorText(error)}`);
        return null;
      }
    },
    create: (name?: string) => switchProject(() => api.createProject(name), 'Project creation'),
    open: (projectId: string) => switchProject(() => api.openProject(projectId), 'Project opening'),
    async delete(projectId: string) {
      const { hostScope } = mirror();
      const name = selectBoot(mirror())?.projectState.projects.find(
        (project) => project.projectId === projectId,
      )?.name;
      try {
        const next = await api.deleteProject(projectId);
        if (sameHost(hostScope)) notify.success('Project deleted', { message: name ?? projectId });
        return next;
      } catch (error) {
        if (sameHost(hostScope)) notify.error('Project deletion failed', { cause: error });
        return null;
      }
    },
    async rename(name: string) {
      const { hostScope } = mirror();
      try {
        return await api.renameProject(name);
      } catch (error) {
        if (sameHost(hostScope)) reportError(`Project rename failed: ${errorText(error)}`);
        return null;
      }
    },
    async exportPackage() {
      const name = selectSession(mirror())?.projectName?.trim() || 'Untitled Project';
      let path: string | null;
      try {
        path = await saveProjectPackage(name);
      } catch (error) {
        reportDialogFailure(error);
        return;
      }
      if (!path) return;
      try {
        const result = await api.exportProject(path);
        notify.success('Project exported', { message: result.path });
      } catch (error) {
        notify.error('Export failed', {
          message: 'The current session is unchanged.',
          cause: error,
        });
      }
    },
    async importPackage() {
      let path: string | null;
      try {
        path = await openProjectPackage();
      } catch (error) {
        reportDialogFailure(error);
        return;
      }
      if (!path) return;
      const imported = await switchProject(() => api.importProject(path.trim()), 'Project import');
      if (!imported) return;
      const { activeProjectId, projects } = imported.projectState;
      notify.success('Project imported', {
        message:
          projects.find((project) => project.projectId === activeProjectId)?.name ??
          activeProjectId,
      });
    },
    async importScore() {
      const path = await openScoreYaml().catch(reportDialogFailure);
      if (!path) return;
      await switchProject(
        () => withScoreBindings(api, (bindings) => api.importScore(path, bindings)),
        'Score import',
      );
    },
    async rebuildScore(options?: { path?: string }): Promise<ScoreRebuild | null> {
      const { hostScope } = mirror();
      try {
        const rebuilt = await withScoreBindings(api, (bindings) =>
          api.rebuildScore(options?.path, bindings),
        );
        if (!rebuilt || !sameHost(hostScope)) return null;
        if (rebuilt.changed)
          notify.success('Score synchronized', { message: rebuilt.path ?? 'Linked Score' });
        else if (rebuilt.yamlChanged)
          notify.success('Score saved', { message: 'Playback is unchanged.' });
        else if (rebuilt.linkChanged)
          notify.success('Score link updated', { message: 'Playback is unchanged.' });
        else notify.info('Score is already synchronized');
        return rebuilt;
      } catch (error) {
        if (sameHost(hostScope)) notify.error('Score rebuild failed', { cause: error });
        return null;
      }
    },
    async restoreScore() {
      const { hostScope } = mirror();
      try {
        const restored = await api.restoreScore();
        if (!sameHost(hostScope)) return null;
        notify.success('Score restored', { message: restored.path });
        return restored;
      } catch (error) {
        if (sameHost(hostScope)) notify.error('Score restore failed', { cause: error });
        return null;
      }
    },
    async undo() {
      if (!mirror().projectSwitching && selectCanonical(mirror())?.history.canUndo)
        await commit(api.undoSession());
    },
    async redo() {
      if (!mirror().projectSwitching && selectCanonical(mirror())?.history.canRedo)
        await commit(api.redoSession());
    },
  };
}
