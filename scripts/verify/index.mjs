import { npmCommand, run, runStep, tauriEnv, tryRun } from '../lib/exec.mjs';
import { verifyCppDeps } from './cpp-deps.mjs';
import { verifyCrateDeps } from './crate-deps.mjs';
import { parseCppFormatArgs, verifyCppFormat } from './cpp-format.mjs';

const npm = npmCommand();

function runCargoMachete() {
  const probe = tryRun('cargo-machete', ['--version'], { stdio: 'ignore' });
  if (probe.error?.code === 'ENOENT') {
    if (process.env.CI) {
      throw new Error('cargo-machete is required in CI but is not installed.');
    }
    console.warn('cargo-machete is not installed; skipping cargo machete.');
    return;
  }
  if (probe.error) throw probe.error;
  if (probe.status !== 0) {
    throw new Error(`cargo-machete --version exited with status ${probe.status ?? 'unknown'}`);
  }
  run('cargo', ['machete']);
}

/** Advisories with no fix to take yet. The audit fails again after `until`, to look once more. */
const DEFERRED_ADVISORIES = [
  // zbus 5, which tauri-plugin-single-instance requires on Linux. Fixed in zbus 6.9.0.
  { id: 'RUSTSEC-2026-0724', until: '2027-03-31' },
];

function runCargoAudit() {
  const probe = tryRun('cargo-audit', ['--version'], { stdio: 'ignore' });
  if (probe.error?.code === 'ENOENT') {
    if (process.env.CI) {
      throw new Error('cargo-audit is required in CI but is not installed.');
    }
    console.warn('cargo-audit is not installed; skipping cargo audit.');
    return;
  }
  if (probe.error) throw probe.error;
  if (probe.status !== 0) {
    throw new Error(`cargo-audit --version exited with status ${probe.status ?? 'unknown'}`);
  }
  const today = new Date().toISOString().slice(0, 10);
  const deferred = DEFERRED_ADVISORIES.filter(({ until }) => today <= until);
  run('cargo', ['audit', ...deferred.flatMap(({ id }) => ['--ignore', id])]);
}

function verifyContracts() {
  runStep('Verify contracts', () => {
    run(process.execPath, ['scripts/gen/contracts.mjs', '--check']);
  });
}

function verifyRust() {
  runStep('cargo fmt', () => {
    run('cargo', ['fmt', '--all', '--check']);
  });
  runStep('Check crate dependencies', verifyCrateDeps);
  runStep('cargo machete', runCargoMachete);
  runStep('cargo audit', runCargoAudit);
  runStep('cargo clippy (workspace)', () => {
    run('cargo', [
      'clippy',
      '--manifest-path',
      'Cargo.toml',
      '--workspace',
      '--exclude',
      'riffra-desktop',
      '--all-targets',
      '--',
      '-D',
      'warnings',
    ]);
  });
  runStep('cargo test (workspace)', () => {
    run('cargo', [
      'test',
      '--manifest-path',
      'Cargo.toml',
      '--workspace',
      '--exclude',
      'riffra-desktop',
    ]);
  });
}

function verifyTauri() {
  const env = tauriEnv();
  runStep('cargo clippy (Tauri)', () => {
    run(
      'cargo',
      [
        'clippy',
        '--manifest-path',
        'apps/desktop/src-tauri/Cargo.toml',
        '--all-targets',
        '--',
        '-D',
        'warnings',
      ],
      { env },
    );
  });
  runStep('cargo test (Tauri)', () => {
    run(
      'cargo',
      [
        'test',
        '--manifest-path',
        'apps/desktop/src-tauri/Cargo.toml',
        '--',
        '--skip',
        'export_types',
      ],
      { env },
    );
  });
  runStep('Check generated types', () => {
    run(process.execPath, ['scripts/gen/types.mjs', '--check'], { env });
  });
}

function verifyNode({ build }) {
  runStep('format:check', () => {
    run(npm, ['run', 'format:check']);
  });
  runStep('lint', () => {
    run(npm, ['run', 'lint']);
  });
  runStep('knip', () => {
    run(npm, ['run', 'knip']);
  });
  runStep('typecheck', () => {
    run(npm, ['run', 'typecheck']);
  });
  runStep('test', () => {
    run(npm, ['run', 'test']);
  });
  runStep('npm audit', () => {
    run(npm, ['audit']);
  });
  if (build) {
    runStep('build', () => {
      run(npm, ['run', 'build']);
    });
  }
}

function verifyFast() {
  runStep('format:check', () => {
    run(npm, ['run', 'format:check']);
  });
  runStep('lint', () => {
    run(npm, ['run', 'lint']);
  });
  runStep('knip', () => {
    run(npm, ['run', 'knip']);
  });
  runStep('typecheck', () => {
    run(npm, ['run', 'typecheck']);
  });
  runStep('cargo fmt', () => {
    run('cargo', ['fmt', '--all', '--check']);
  });
  runStep('Check crate dependencies', verifyCrateDeps);
  runStep('Check C++ include layers', verifyCppDeps);
  runStep('cargo machete', runCargoMachete);
}

function verifyCpp(args) {
  let formatOnly = false;
  const formatArgs = [];
  for (const arg of args) {
    if (arg === '--format-only') formatOnly = true;
    else formatArgs.push(arg);
  }
  let base;
  try {
    base = parseCppFormatArgs(formatArgs);
    if (base !== undefined && !formatOnly) {
      throw new Error('--base requires --format-only.');
    }
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    console.error(USAGE);
    process.exit(1);
  }
  runStep('Check clang-format', () => verifyCppFormat(base));
  if (formatOnly) return;
  runStep('Check C++ include layers', verifyCppDeps);
  runStep('Build and test native audio engine', () => {
    if (process.platform === 'win32') {
      run('powershell.exe', [
        '-NoProfile',
        '-ExecutionPolicy',
        'Bypass',
        '-File',
        'native/audio-engine/build.ps1',
        '-Configuration',
        'Debug',
      ]);
    } else {
      run('./native/audio-engine/build.sh', ['Debug']);
    }
  });
}

const USAGE = `Usage: node scripts/verify/index.mjs <command> [options]

Commands:
  fast        format:check, lint, knip, typecheck, cargo fmt, crate deps, cargo machete
  node        format:check, lint, knip, typecheck, test, build (--no-build to skip build)
  rust        cargo fmt, crate deps, cargo machete, cargo clippy, cargo test
  tauri       cargo clippy, cargo test, generated types check
  contracts   Verify contract schemas and C++ codecs
  cpp         clang-format, native audio engine build/test (--format-only, --base <ref>)
  all         contracts, rust, tauri, node`;

function main() {
  const [command, ...args] = process.argv.slice(2);
  if (!command) {
    console.error(USAGE);
    process.exit(1);
  }
  switch (command) {
    case 'fast':
      if (args.length > 0) {
        console.error(USAGE);
        process.exit(1);
      }
      verifyFast();
      break;
    case 'node': {
      const unknown = args.filter((arg) => arg !== '--no-build');
      if (unknown.length > 0) {
        console.error(USAGE);
        process.exit(1);
      }
      verifyNode({ build: !args.includes('--no-build') });
      break;
    }
    case 'rust':
      if (args.length > 0) {
        console.error(USAGE);
        process.exit(1);
      }
      verifyRust();
      break;
    case 'tauri':
      if (args.length > 0) {
        console.error(USAGE);
        process.exit(1);
      }
      verifyTauri();
      break;
    case 'contracts':
      if (args.length > 0) {
        console.error(USAGE);
        process.exit(1);
      }
      verifyContracts();
      break;
    case 'cpp':
      verifyCpp(args);
      break;
    case 'all':
      if (args.length > 0) {
        console.error(USAGE);
        process.exit(1);
      }
      verifyContracts();
      verifyRust();
      verifyTauri();
      verifyNode({ build: true });
      break;
    default:
      console.error(`Unknown command: ${command}\n\n${USAGE}`);
      process.exit(1);
  }
}

main();
