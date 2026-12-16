import { run, runStep, tryRun } from '../lib/exec.mjs';

const check = process.argv.includes('--check');

runStep(check ? 'Verify contract schemas' : 'Generate contract schemas', () => {
  run(
    'cargo',
    [
      'test',
      '--manifest-path',
      'Cargo.toml',
      '-p',
      'riffra-engine',
      'execution::schema::tests::contract_schema_is_current',
      '--',
      '--exact',
    ],
    check ? {} : { env: { RIFFRA_UPDATE_CONTRACT_SCHEMAS: '1' } },
  );
});

runStep(check ? 'Verify C++ contract codecs' : 'Generate C++ contract codecs', () => {
  const pythonCandidates = process.platform === 'win32' ? ['python'] : ['python3', 'python'];
  for (const python of pythonCandidates) {
    const args = ['contracts/codegen/generate_cpp.py'];
    if (check) args.push('--check');
    const result = tryRun(python, args);
    if (result.error?.code === 'ENOENT') continue;
    if (result.error) throw result.error;
    if (result.status !== 0) {
      throw new Error(`${python} exited with status ${result.status ?? 'unknown'}`);
    }
    return;
  }
  throw new Error('Python 3 is required to generate the C++ contract codecs.');
});
