import type {
  ArrangementMutationResult,
  HistoryDiff,
  HistoryDiffParams,
  HistoryList,
  ProjectActivationResult,
  ProjectExport,
  ProjectState,
  ScoreRebuild,
  ScoreRestore,
  VisualExport,
} from '@/model/generated';
import type { SessionSettingsPatch } from '@/model/generated';
import type { VisualSnapshot } from '@riffra/visual-renderer';
import { dispatchControl } from '@/native/invoke';

export interface ProjectApi {
  listHistory(): Promise<HistoryList>;
  diffHistory(params: HistoryDiffParams): Promise<HistoryDiff>;
  restoreHistory(revision: number): Promise<ArrangementMutationResult>;
  undoSession(): Promise<ArrangementMutationResult>;
  redoSession(): Promise<ArrangementMutationResult>;
  exportProject(path: string): Promise<ProjectExport>;
  listProjects(): Promise<ProjectState>;
  createProject(name?: string): Promise<ProjectActivationResult>;
  openProject(projectId: string): Promise<ProjectActivationResult>;
  deleteProject(projectId: string): Promise<ProjectState>;
  renameProject(name: string): Promise<ProjectState>;
  importProject(path: string): Promise<ProjectActivationResult>;
  updateSessionSettings(patch: SessionSettingsPatch): Promise<ArrangementMutationResult>;
  importScore(path: string, bindings: Record<string, string>): Promise<ProjectActivationResult>;
  rebuildScore(path: string | undefined, bindings: Record<string, string>): Promise<ScoreRebuild>;
  restoreScore(): Promise<ScoreRestore>;
  getVisualSnapshot(): Promise<VisualSnapshot | null>;
  exportVisual(path: string): Promise<VisualExport>;
}

async function listHistory(): Promise<HistoryList> {
  return dispatchControl({ command: 'history.list', params: {} });
}

async function diffHistory(params: HistoryDiffParams): Promise<HistoryDiff> {
  return dispatchControl({ command: 'history.diff', params });
}

async function restoreHistory(revision: number): Promise<ArrangementMutationResult> {
  return dispatchControl({ command: 'history.restore', params: { revision } });
}

async function undoSession(): Promise<ArrangementMutationResult> {
  return dispatchControl({ command: 'history.undo', params: {} });
}

async function redoSession(): Promise<ArrangementMutationResult> {
  return dispatchControl({ command: 'history.redo', params: {} });
}

async function exportProject(path: string): Promise<ProjectExport> {
  return dispatchControl({ command: 'project.export', params: { output: path } });
}

async function listProjects(): Promise<ProjectState> {
  return dispatchControl({ command: 'project.list', params: {} });
}

async function createProject(name?: string): Promise<ProjectActivationResult> {
  return dispatchControl({ command: 'project.create', params: { name: name ?? null } });
}

async function openProject(projectId: string): Promise<ProjectActivationResult> {
  return dispatchControl({ command: 'project.open', params: { projectId } });
}

async function deleteProject(projectId: string): Promise<ProjectState> {
  return dispatchControl({ command: 'project.delete', params: { projectId } });
}

async function renameProject(name: string): Promise<ProjectState> {
  return dispatchControl({ command: 'project.rename', params: { name } });
}

async function importProject(path: string): Promise<ProjectActivationResult> {
  return dispatchControl({ command: 'project.import', params: { path } });
}

async function updateSessionSettings(
  patch: SessionSettingsPatch,
): Promise<ArrangementMutationResult> {
  return dispatchControl({ command: 'session.settings.update', params: patch });
}

async function importScore(
  path: string,
  bindings: Record<string, string>,
): Promise<ProjectActivationResult> {
  return dispatchControl({ command: 'project.import-score', params: { path, bindings } });
}

async function rebuildScore(
  path: string | undefined,
  bindings: Record<string, string>,
): Promise<ScoreRebuild> {
  return dispatchControl({ command: 'project.rebuild-score', params: { path, bindings } });
}

async function restoreScore(): Promise<ScoreRestore> {
  return dispatchControl({ command: 'project.restore-score', params: {} });
}

async function getVisualSnapshot(): Promise<VisualSnapshot | null> {
  return dispatchControl({ command: 'project.visual-snapshot', params: {} });
}

async function exportVisual(path: string): Promise<VisualExport> {
  return dispatchControl({ command: 'project.export-visual', params: { path } });
}

export const projectApi: ProjectApi = {
  listHistory,
  diffHistory,
  restoreHistory,
  undoSession,
  redoSession,
  exportProject,
  listProjects,
  createProject,
  openProject,
  deleteProject,
  renameProject,
  importProject,
  updateSessionSettings,
  importScore,
  rebuildScore,
  restoreScore,
  getVisualSnapshot,
  exportVisual,
};
