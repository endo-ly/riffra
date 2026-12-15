import { readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const repositoryRoot = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const desktopDir = join(repositoryRoot, 'apps/desktop/src/model/generated');
const visualDir = join(repositoryRoot, 'packages/visual-renderer/src/generated');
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
