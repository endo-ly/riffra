import { NativeCommandError } from '@/native/invoke';

function unsupported(): never {
  throw new NativeCommandError({
    code: 'unsupported',
    message: 'File dialogs are only available in the Desktop app.',
  });
}

export async function openMidiFile(): Promise<string | null> {
  unsupported();
}

export async function openProjectPackage(): Promise<string | null> {
  unsupported();
}

export async function chooseRenderDirectory(): Promise<string | null> {
  unsupported();
}

export async function saveRenderWav(_defaultName: string): Promise<string | null> {
  unsupported();
}

export async function saveVisualExportFolder(_defaultName: string): Promise<string | null> {
  unsupported();
}

export async function saveProjectPackage(_defaultName: string): Promise<string | null> {
  unsupported();
}

export async function openScoreYaml(): Promise<string | null> {
  unsupported();
}

export async function openScoreInstrumentDefinition(_instrumentId: string): Promise<string | null> {
  unsupported();
}
