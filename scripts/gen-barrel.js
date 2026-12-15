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
for (const file of readdirSync(desktopDir)) {
  if (!file.endsWith('.ts') || file === 'index.ts') continue;
  if (visualTypes.has(file.slice(0, -3))) {
    rmSync(join(desktopDir, file));
    continue;
  }
  const path = join(desktopDir, file);
  const source = readFileSync(path, 'utf8');
  const rewritten = source.replace(
    /import type \{ (Visual[A-Za-z]+) \} from "\.\/Visual[A-Za-z]+";/g,
    (match, name) =>
      visualTypes.has(name) ? `import type { ${name} } from "@riffra/visual-renderer";` : match,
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
