// What the package packs, as the sources give it: the manifest, the declarations the build writes, and the projects of the build.
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, expect, test } from 'vitest';
import { destructuredParameters, project } from '../../../tests/support/packaging.ts';

const packageDir = fileURLToPath(new URL('..', import.meta.url));

test('the manifest packs dist alone and names no dependency', () => {
  const { files, dependencies, optionalDependencies, peerDependencies, devDependencies } = JSON.parse(fs.readFileSync(new URL('../package.json', import.meta.url), 'utf8')) as Record<string, unknown>;
  expect({ files, dependencies, optionalDependencies, peerDependencies, devDependencies }).toEqual({ files: ['dist'] });
});

test('no declaration has a destructuring pattern as a parameter', () => {
  expect(destructuredParameters(packageDir)).toEqual([]);
});

test('the build check detects changed outputs and outputs of a deleted source', { timeout: 30000 }, ({ onTestFinished }) => {
  const root = fs.mkdtempSync(path.join(tmpdir(), 'armuser-check-'));
  onTestFinished(() => fs.rmSync(root, { recursive: true, force: true }));
  const pkg = path.join(root, 'packages', 'core');
  fs.mkdirSync(path.join(root, 'tools'));
  fs.mkdirSync(pkg, { recursive: true });
  for (const file of ['src', 'package.json', 'tsconfig.json']) fs.cpSync(path.join(packageDir, file), path.join(pkg, file), { recursive: true });
  fs.copyFileSync(path.resolve(packageDir, '../tsconfig.base.json'), path.join(root, 'packages', 'tsconfig.base.json'));
  fs.copyFileSync(path.resolve(packageDir, '../../tools/build_js.ts'), path.join(root, 'tools', 'build_js.ts'));
  fs.symlinkSync(path.resolve(packageDir, '../../node_modules'), path.join(root, 'node_modules'), 'junction');
  const removed = path.join(pkg, 'src', 'removed.ts');
  fs.writeFileSync(removed, 'export const sample: number = 1;\n');

  const build = (...args: string[]) => spawnSync(process.execPath, [path.join(root, 'tools', 'build_js.ts'), ...args], { cwd: pkg, encoding: 'utf8' });
  const initial = build();
  expect(initial.status, initial.stderr).toBe(0);
  const clean = build('--check');
  expect(clean.status, clean.stderr).toBe(0);
  fs.unlinkSync(removed);
  for (const file of ['core.js', 'core.d.ts']) fs.appendFileSync(path.join(pkg, 'dist', file), '\n// modified output\n');
  const changed = build('--check');
  expect(changed.status).toBe(1);
  expect(changed.stderr).toContain(path.join('dist', 'core.js'));
  expect(changed.stderr).toContain(path.join('dist', 'core.d.ts'));
  expect(changed.stderr).toContain(path.join('dist', 'removed.js'));
  expect(changed.stderr).toContain(path.join('dist', 'removed.d.ts'));
});

describe('the project of the sources', () => {
  test('has no types of Node and no DOM library, and no Node file', () => {
    const { types, lib, files } = project(packageDir, 'tsconfig.json');
    expect({ types, lib }).toEqual({ types: [], lib: ['es2024', 'webworker'] });
    expect(files.length).toBeGreaterThan(0);
  });

  test('packages/tsconfig.json names the five projects of the three packages', () => {
    const { references } = JSON.parse(fs.readFileSync(new URL('../../tsconfig.json', import.meta.url), 'utf8')) as { references: { path: string }[] };
    expect(references.map((r) => r.path)).toEqual(['core', 'linux', 'linux/tsconfig.host-node.json', 'node-api', 'node-api/tsconfig.node.json']);
  });
});
