import type { AssetId, LibraryAsset, RecordingAsset } from '@/model/generated';
import type { HostBridge } from '@/native/invoke';

export interface LibraryApi {
  listRecordings(query?: string): Promise<RecordingAsset[]>;
  renameRecording(id: string, name: string): Promise<string>;
  deleteRecording(id: string): Promise<void>;
  archiveRecording(id: string): Promise<string>;
  promoteRecording(id: string): Promise<string>;
  tagRecording(id: string, tag: string | null, note: string | null): Promise<LibraryAsset>;
  detectDuplicateRecordings(): Promise<string[][]>;
  searchLibrary(query: string): Promise<LibraryAsset[]>;
  updateLibraryAsset(id: string, tag: string | null, note: string | null): Promise<LibraryAsset>;
  importMidiFile(path: string, name?: string): Promise<AssetId>;
  importMidiBytes(name: string, bytes: number[]): Promise<AssetId>;
}

export function createLibraryApi(bridge: HostBridge): LibraryApi {
  async function listRecordings(query?: string): Promise<RecordingAsset[]> {
    return bridge.dispatchControl({ command: 'record.list', params: { query: query ?? null } });
  }

  async function renameRecording(id: string, name: string): Promise<string> {
    return bridge.dispatchControl({ command: 'record.rename', params: { id, newName: name } });
  }

  async function deleteRecording(id: string): Promise<void> {
    await bridge.dispatchControl({ command: 'record.delete', params: { id } });
  }

  async function archiveRecording(id: string): Promise<string> {
    return bridge.dispatchControl({ command: 'record.archive', params: { id } });
  }

  async function promoteRecording(id: string): Promise<string> {
    return bridge.dispatchControl({ command: 'record.promote', params: { id } });
  }

  async function tagRecording(
    id: string,
    tag: string | null,
    note: string | null,
  ): Promise<LibraryAsset> {
    return bridge.dispatchControl({ command: 'record.tag', params: { id, tag, note } });
  }

  async function detectDuplicateRecordings(): Promise<string[][]> {
    return bridge.dispatchControl({ command: 'record.duplicates', params: {} });
  }

  async function searchLibrary(query: string): Promise<LibraryAsset[]> {
    if (!query.trim()) return [];
    return bridge.dispatchControl({ command: 'asset.search', params: { query } });
  }

  async function updateLibraryAsset(
    id: string,
    tag: string | null,
    note: string | null,
  ): Promise<LibraryAsset> {
    return bridge.dispatchControl({ command: 'asset.update', params: { id, tag, note } });
  }

  async function importMidiFile(path: string, name?: string): Promise<AssetId> {
    return bridge.dispatchControl({
      command: 'asset.import-midi',
      params: { path, name: name ?? null },
    });
  }

  async function importMidiBytes(name: string, bytes: number[]): Promise<AssetId> {
    return bridge.invokeHost<AssetId>('import_midi_bytes', { name, bytes });
  }

  return {
    listRecordings,
    renameRecording,
    deleteRecording,
    archiveRecording,
    promoteRecording,
    tagRecording,
    detectDuplicateRecordings,
    searchLibrary,
    updateLibraryAsset,
    importMidiFile,
    importMidiBytes,
  };
}
