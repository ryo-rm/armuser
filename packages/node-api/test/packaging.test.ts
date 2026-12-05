// What the package packs, as the sources give it: the manifest, the declarations the build writes, and the projects of the build.
import fs from 'node:fs';
import { fileURLToPath } from 'node:url';
import { expect, test } from 'vitest';
import { destructuredParameters, project } from '../../../tests/support/packaging.ts';

const packageDir = fileURLToPath(new URL('..', import.meta.url));

test('the manifest packs dist alone and depends on @armuser/linux alone', () => {
  const { files, dependencies, optionalDependencies, peerDependencies, devDependencies } = JSON.parse(fs.readFileSync(new URL('../package.json', import.meta.url), 'utf8')) as Record<string, unknown>;
  expect({ files, dependencies, optionalDependencies, peerDependencies, devDependencies }).toEqual({ files: ['dist'], dependencies: { '@armuser/linux': 'workspace:^' } });
});

test('no declaration has a destructuring pattern as a parameter', () => {
  expect(destructuredParameters(packageDir)).toEqual([]);
});

// The entry for workers uses nothing of Node: only the project of the two Node files has its types, and a Node name anywhere else is an error of the build (TS2591).
// No project has the DOM library (a worker has no document and no window): a DOM name is an error of the build too (TS2584).
test.each([['tsconfig.json', false], ['tsconfig.node.json', true]])('the project %s has the types of Node: %s', (file, node) => {
  const { types, lib, files } = project(packageDir, file);
  expect({ types, lib }).toEqual({ types: node ? ['node'] : [], lib: ['es2024', 'webworker'] });
  expect(files.length).toBeGreaterThan(0);
  expect(files.filter((f) => ['./src/index.node.ts', './src/parts.node.ts'].includes(f) !== node)).toEqual([]);
});
