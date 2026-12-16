import { spawnSync } from 'node:child_process';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

export const REPO_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '../..');
export const TAURI_EMPTY_BUNDLE_CONFIG = '{"bundle":{"externalBin":[],"resources":[]}}';

export function npmCommand() {
  return process.platform === 'win32' ? 'npm.cmd' : 'npm';
}

export function tauriEnv() {
  return process.env.TAURI_CONFIG ? {} : { TAURI_CONFIG: TAURI_EMPTY_BUNDLE_CONFIG };
}

export function tryRun(command, args, options = {}) {
  const { env, ...rest } = options;
  const isWindowsScript = process.platform === 'win32' && /\.cmd$/i.test(command);
  const executable = isWindowsScript ? (process.env.ComSpec ?? 'cmd.exe') : command;
  const commandArgs = isWindowsScript ? ['/d', '/s', '/c', command, ...args] : args;
  return spawnSync(executable, commandArgs, {
    cwd: REPO_ROOT,
    stdio: 'inherit',
    ...rest,
    env: { ...process.env, ...env },
  });
}

export function run(command, args, options = {}) {
  const result = tryRun(command, args, options);
  if (result.error) throw result.error;
  if (result.status !== 0) {
    const commandLine = [command, ...args].join(' ');
    throw new Error(`Command failed (exit ${result.status ?? 'unknown'}): ${commandLine}`);
  }
  return result;
}

export function runStep(label, fn) {
  const started = performance.now();
  console.log(`\n> ${label}`);
  try {
    fn();
  } catch (error) {
    const elapsed = Math.round(performance.now() - started);
    console.error(`\nX ${label} failed (${elapsed}ms)`);
    console.error(error instanceof Error ? error.message : String(error));
    process.exit(1);
  }
  const elapsed = Math.round(performance.now() - started);
  console.log(`\nOK ${label} (${elapsed}ms)`);
}
