import { readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { REPO_ROOT, run, runStep, tauriEnv, tryRun } from '../lib/exec.mjs';

const check = process.argv.includes('--check');
const desktopDir = join(REPO_ROOT, 'apps/desktop/src/model/generated');
const visualDir = join(REPO_ROOT, 'packages/visual-renderer/src/generated');

runStep('Generate TypeScript types', () => {
  run(
    'cargo',
    [
      'test',
      '--manifest-path',
      'Cargo.toml',
      '-p',
      'riffra-desktop',
      'types::export_types',
      '--',
      '--exact',
    ],
    { env: tauriEnv() },
  );
});

runStep('Rebuild generated type barrels', () => {
  const visualTypes = new Set(
    readdirSync(visualDir)
      .filter((file) => file.endsWith('.ts') && file !== 'index.ts')
      .map((file) => file.slice(0, -3)),
  );
  const isVisualOwned = (name) =>
    name.startsWith('Visual') || name === 'ChordRole' || name === 'TrackCategory';
  for (const file of readdirSync(desktopDir)) {
    if (!file.endsWith('.ts') || file === 'index.ts') continue;
    const name = file.slice(0, -3);
    if (visualTypes.has(name) && isVisualOwned(name)) {
      rmSync(join(desktopDir, file));
      continue;
    }
    const path = join(desktopDir, file);
    const source = readFileSync(path, 'utf8');
    const rewritten = source.replace(
      /import type \{ (Visual[A-Za-z]+) \} from "\.\/Visual[A-Za-z]+";/g,
      (match, typeName) =>
        visualTypes.has(typeName) && isVisualOwned(typeName)
          ? `import type { ${typeName} } from "@riffra/visual-renderer";`
          : match,
    );
    if (rewritten !== source) writeFileSync(path, rewritten);
  }
  for (const directory of [desktopDir, visualDir]) {
    const types = readdirSync(directory)
      .filter((file) => file.endsWith('.ts') && file !== 'index.ts')
      .map((file) => file.slice(0, -3))
      .sort();
    const barrel = `${types.map((name) => `export type { ${name} } from './${name}';`).join('\n')}\n`;
    writeFileSync(join(directory, 'index.ts'), barrel);
  }
});

if (check) {
  runStep('Check generated types are up to date', () => {
    const paths = ['apps/desktop/src/model/generated', 'packages/visual-renderer/src/generated'];
    const status = tryRun('git', ['status', '--porcelain', '--', ...paths], {
      encoding: 'utf8',
      stdio: ['ignore', 'pipe', 'pipe'],
    });
    if (status.error) throw status.error;
    if (status.status !== 0) {
      throw new Error(`git status exited with status ${status.status ?? 'unknown'}`);
    }
    if (status.stdout.trim() !== '') {
      const diffStat = tryRun('git', ['diff', '--stat', '--', ...paths], {
        encoding: 'utf8',
        stdio: ['ignore', 'pipe', 'pipe'],
      });
      if (diffStat.error) throw diffStat.error;
      if (diffStat.status !== 0) {
        throw new Error(`git diff exited with status ${diffStat.status ?? 'unknown'}`);
      }
      console.error(status.stdout.trimEnd());
      if (diffStat.stdout.trim() !== '') console.error(diffStat.stdout.trimEnd());
      throw new Error(
        'Generated TypeScript types are out of date. Run `npm run gen:types` to regenerate them.',
      );
    }
  });
}
