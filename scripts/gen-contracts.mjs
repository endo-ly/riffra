import { spawnSync } from 'node:child_process';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const repositoryRoot = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const check = process.argv.includes('--check');

function run(command, args, options = {}) {
  const result = spawnSync(command, args, {
    cwd: repositoryRoot,
    stdio: 'inherit',
    env: { ...process.env, ...options.env },
  });
  if (result.error) throw result.error;
  if (result.status !== 0) process.exit(result.status ?? 1);
}

run(
  'cargo',
  [
    'test',
    '--manifest-path',
    'Cargo.toml',
    '-p',
    'riffra-runtime',
    'audio::wire::schema::tests::contract_schema_is_current',
    '--',
    '--exact',
  ],
  check ? {} : { env: { RIFFRA_UPDATE_CONTRACT_SCHEMAS: '1' } },
);

const pythonCandidates = process.platform === 'win32' ? ['python'] : ['python3', 'python'];
let generated = false;
for (const python of pythonCandidates) {
  const args = ['contracts/codegen/generate_cpp.py'];
  if (check) args.push('--check');
  const result = spawnSync(python, args, {
    cwd: repositoryRoot,
    stdio: 'inherit',
  });
  if (result.error?.code === 'ENOENT') continue;
  if (result.error) throw result.error;
  if (result.status !== 0) process.exit(result.status ?? 1);
  generated = true;
  break;
}
if (!generated) {
  console.error('Python 3 is required to generate the C++ contract codecs.');
  process.exit(1);
}
