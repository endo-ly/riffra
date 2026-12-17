import { readdirSync, readFileSync, statSync } from 'node:fs';
import { join, relative, resolve, sep } from 'node:path';
import { pathToFileURL } from 'node:url';
import { REPO_ROOT } from '../lib/exec.mjs';

const SOURCE_ROOT = join(REPO_ROOT, 'native/audio-engine/src');

const LAYERS = new Map([
  ['contract', 0],
  ['concurrency', 0],
  ['automation', 0],
  ['protocol', 1],
  ['recording', 1],
  ['effects', 2],
  ['plugins', 2],
  ['instruments', 2],
  ['rig', 2],
  ['preview', 2],
  ['timeline', 3],
  ['pipeline', 3],
  ['render', 3],
  ['device', 3],
  ['app', 4],
]);

const SOURCE_EXTENSIONS = new Set(['.h', '.hpp', '.c', '.cc', '.cpp', '.cxx']);

function sourceFiles(directory) {
  return readdirSync(directory).flatMap((entry) => {
    const path = join(directory, entry);
    if (statSync(path).isDirectory()) return sourceFiles(path);
    return SOURCE_EXTENSIONS.has(entry.slice(entry.lastIndexOf('.'))) ? [path] : [];
  });
}

function includeLines(file) {
  const lines = readFileSync(file, 'utf8').split(/\r?\n/);
  const includes = [];
  let inBlockComment = false;
  lines.forEach((line, index) => {
    const trimmed = line.trim();
    if (inBlockComment) {
      if (trimmed.includes('*/')) inBlockComment = false;
      return;
    }
    if (trimmed.startsWith('//')) return;
    if (trimmed.startsWith('/*')) {
      if (!trimmed.includes('*/')) inBlockComment = true;
      return;
    }
    const match = trimmed.match(/^#\s*include\s+"([^"]+)"/);
    if (match) includes.push({ line: index + 1, target: match[1] });
  });
  return includes;
}

function includeTargetDir(sourceRelativePath, target) {
  const resolved =
    target.startsWith('./') || target.startsWith('../')
      ? joinRelativePosix(sourceRelativePath, target)
      : target;
  if (!resolved || resolved.startsWith('../')) return null;
  return resolved.split('/')[0];
}

function joinRelativePosix(sourceRelativePath, target) {
  const sourceDirectory = sourceRelativePath.split('/').slice(0, -1);
  const parts = [...sourceDirectory];
  for (const segment of target.split('/')) {
    if (segment === '' || segment === '.') continue;
    if (segment === '..') {
      if (parts.length === 0) return `../${target}`;
      parts.pop();
    } else {
      parts.push(segment);
    }
  }
  return parts.join('/');
}

export function verifyCppDeps() {
  const errors = [];
  for (const entry of readdirSync(SOURCE_ROOT, { withFileTypes: true })) {
    if (entry.isDirectory() && !LAYERS.has(entry.name)) {
      errors.push(
        `${relative(REPO_ROOT, join(SOURCE_ROOT, entry.name)).split(sep).join('/')}: unregistered top-level directory in native/audio-engine/src`,
      );
    }
  }

  for (const file of sourceFiles(SOURCE_ROOT)) {
    const relativePath = relative(REPO_ROOT, file).split(sep).join('/');
    const relativeToSource = relative(SOURCE_ROOT, file).split(sep).join('/');
    const sourceDir = relativeToSource.split('/')[0];
    const sourceLayer = LAYERS.get(sourceDir);
    if (sourceLayer === undefined) continue;

    for (const { line, target } of includeLines(file)) {
      const targetDir = includeTargetDir(relativeToSource, target);
      if (!targetDir || !LAYERS.has(targetDir)) continue;
      const targetLayer = LAYERS.get(targetDir);
      if (targetLayer <= sourceLayer) continue;
      errors.push(
        `${relativePath}:${line}: #include "${target}" is not allowed (${sourceDir} L${sourceLayer} -> ${targetDir} L${targetLayer})`,
      );
    }
  }

  if (errors.length > 0) {
    throw new Error(
      `C++ include layer violations:\n${errors.map((error) => `  ${error}`).join('\n')}`,
    );
  }
  console.log(`C++ include layers OK (${LAYERS.size} directories).`);
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  try {
    verifyCppDeps();
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    process.exit(1);
  }
}
