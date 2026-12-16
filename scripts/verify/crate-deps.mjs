// Enforces the workspace crate dependency layers.
//
// Layers (a crate may only depend on crates in lower layers, plus the
// dev-dependency exceptions below):
//
//   riffra-core, riffra-control        leaves: domain types / host protocol
//   riffra-api                         -> control, core (the command contract)
//   riffra-host                        -> core
//   riffra-catalog                     -> api, core, host
//   riffra-score                       -> api, catalog, core, host
//   riffra-engine                      -> api, catalog, core, host
//   riffra-runtime (composition root)  -> api, catalog, control, core, engine, host, score
//   apps                               -> runtime/api as needed
//
// Adding a workspace crate, or a new dependency edge, requires updating the
// tables here in the same change.
import { execFileSync } from 'node:child_process';
import { readdirSync, readFileSync, statSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { pathToFileURL } from 'node:url';
import { REPO_ROOT } from '../lib/exec.mjs';

const root = REPO_ROOT;

const ALLOWED = new Map([
  ['riffra-core', []],
  ['riffra-control', []],
  ['riffra-host', ['riffra-core']],
  ['riffra-api', ['riffra-control', 'riffra-core']],
  ['riffra-catalog', ['riffra-api', 'riffra-core', 'riffra-host']],
  ['riffra-score', ['riffra-api', 'riffra-catalog', 'riffra-core', 'riffra-host']],
  ['riffra-engine', ['riffra-api', 'riffra-catalog', 'riffra-core', 'riffra-host']],
  [
    'riffra-runtime',
    [
      'riffra-api',
      'riffra-catalog',
      'riffra-control',
      'riffra-core',
      'riffra-engine',
      'riffra-host',
      'riffra-score',
    ],
  ],
  ['riffra-cli', ['riffra-api', 'riffra-control', 'riffra-core', 'riffra-runtime']],
  ['riffra-mcp', ['riffra-api', 'riffra-control']],
  ['riffra-desktop', ['riffra-api', 'riffra-control', 'riffra-core', 'riffra-runtime']],
]);

// Dev-dependency edges beyond the normal layer rule. The MCP server talks to
// a live host through riffra-api; only its integration test embeds a host.
const ALLOWED_DEV = new Map([['riffra-mcp', ['riffra-runtime']]]);

function rustFiles(dir) {
  return readdirSync(dir).flatMap((entry) => {
    const path = join(dir, entry);
    return statSync(path).isDirectory() ? rustFiles(path) : path.endsWith('.rs') ? [path] : [];
  });
}

export function verifyCrateDeps() {
  const metadata = JSON.parse(
    execFileSync('cargo', ['metadata', '--format-version', '1', '--no-deps'], {
      cwd: root,
      encoding: 'utf8',
    }),
  );

  const workspaceIds = new Set(metadata.workspace_members);
  const packages = metadata.packages.filter((pkg) => workspaceIds.has(pkg.id));
  const errors = [];

  for (const pkg of packages) {
    if (!ALLOWED.has(pkg.name)) {
      errors.push(
        `${pkg.name}: workspace crate is missing from the allowed table in scripts/verify/crate-deps.mjs`,
      );
    }
  }
  for (const name of ALLOWED.keys()) {
    if (!packages.some((pkg) => pkg.name === name)) {
      errors.push(`${name}: in the allowed table but not a workspace crate; remove the entry`);
    }
  }

  for (const pkg of packages) {
    const allowed = new Set(ALLOWED.get(pkg.name) ?? []);
    const allowedDev = new Set([...allowed, ...(ALLOWED_DEV.get(pkg.name) ?? [])]);
    for (const dep of pkg.dependencies) {
      if (!dep.name.startsWith('riffra-')) continue;
      const permitted = dep.kind === 'dev' ? allowedDev : allowed;
      if (!permitted.has(dep.name)) {
        errors.push(
          `${pkg.name} -> ${dep.name} (${dep.kind ?? 'normal'}): dependency is not in the allowed layer table`,
        );
      }
    }
  }

  // Inside riffra-runtime, the dispatcher is a lower module than the live host:
  // it must not reference crate::host. The host may depend on the dispatcher
  // (borrowed dispatch), never the other way around. Shared project state lives
  // in riffra-host (open_project) for exactly this reason.
  const dispatcherDir = join(root, 'crates/riffra-runtime/src/dispatcher');
  for (const file of rustFiles(dispatcherDir)) {
    const lines = readFileSync(file, 'utf8').split('\n');
    lines.forEach((line, index) => {
      if (!line.trimStart().startsWith('//') && line.includes('crate::host::')) {
        errors.push(
          `${file.slice(root.length + 1)}:${index + 1}: dispatcher must not reference crate::host (use riffra_host::open_project)`,
        );
      }
    });
  }

  if (errors.length > 0) {
    throw new Error(
      `Crate dependency layers violated:\n${errors.map((error) => `  ${error}`).join('\n')}`,
    );
  }
  console.log(`Crate dependency layers OK (${packages.length} workspace crates).`);
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  try {
    verifyCrateDeps();
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    process.exit(1);
  }
}
