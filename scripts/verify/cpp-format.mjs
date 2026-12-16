import { run, tryRun } from '../lib/exec.mjs';

function parseBase() {
  const args = process.argv.slice(2);
  const index = args.indexOf('--base');
  if (index === -1) return undefined;
  const base = args[index + 1];
  if (!base || base.startsWith('--')) {
    throw new Error('--base requires a git ref.');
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

try {
  const files = listFiles(parseBase());
  if (files.length === 0) {
    console.log('No C/C++ source files to check.');
  } else {
    console.log(`Checking clang-format for ${files.length} C/C++ files.`);
    run('clang-format', ['--style=file', '--dry-run', '--Werror', ...files]);
  }
} catch (error) {
  console.error(error instanceof Error ? error.message : String(error));
  process.exit(1);
}
