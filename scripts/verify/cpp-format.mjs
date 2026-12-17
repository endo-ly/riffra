import { resolve } from 'node:path';
import { pathToFileURL } from 'node:url';
import { run, tryRun } from '../lib/exec.mjs';

export function parseCppFormatArgs(args) {
  let base;
  for (let index = 0; index < args.length; index += 1) {
    const arg = args[index];
    if (arg === '--base') {
      const value = args[index + 1];
      if (!value || value.startsWith('--')) {
        throw new Error('--base requires a git ref.');
      }
      base = value;
      index += 1;
    } else if (arg.startsWith('--base=')) {
      const value = arg.slice('--base='.length);
      if (!value) {
        throw new Error('--base requires a git ref.');
      }
      base = value;
    } else {
      throw new Error(`Unknown argument: ${arg}`);
    }
  }
  return base;
}

function listFiles(base) {
  const args = base
    ? ['diff', '--name-only', '--diff-filter=ACMR', `${base}...HEAD`, '--', 'native/audio-engine']
    : ['ls-files', 'native/audio-engine'];
  const result = tryRun('git', args, {
    encoding: 'utf8',
    stdio: ['ignore', 'pipe', 'pipe'],
  });
  if (result.error) throw result.error;
  if (result.status !== 0) {
    throw new Error(`git ${args[0]} exited with status ${result.status ?? 'unknown'}`);
  }
  return result.stdout
    .split(/\r?\n/)
    .filter((file) => /\.(c|cc|cpp|cxx|h|hh|hpp|hxx|mm|m)$/.test(file));
}

export function verifyCppFormat(base) {
  const files = listFiles(base);
  if (files.length === 0) {
    console.log('No C/C++ source files to check.');
  } else {
    console.log(`Checking clang-format for ${files.length} C/C++ files.`);
    run('clang-format', ['--style=file', '--dry-run', '--Werror', ...files]);
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  try {
    verifyCppFormat(parseCppFormatArgs(process.argv.slice(2)));
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    process.exit(1);
  }
}
