// The entry "." of the exports map has the conditions types, workerd, node and default, in that order: a bundler of workers (which sets workerd, and may set node too) must take the
// entry that imports the files of the package, Node the one that reads them, and the compiler the declarations. Resolved here by the resolvers themselves, on the real package.
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { afterAll, describe, expect, test } from 'vitest';
import { remove, work } from './addons.ts';

const packageDir = fileURLToPath(new URL('..', import.meta.url)), repo = path.join(packageDir, '../..');
afterAll(remove);

const resolveIn = (...flags: string[]): string => execFileSync(process.execPath, [...flags, '--input-type=module', '-e', 'console.log(import.meta.resolve(\'@armuser/node-api\'))'], { cwd: packageDir, encoding: 'utf8' }).trim();
const shipped = (url: string): string => path.relative(packageDir, fileURLToPath(url));

test('the conditions are types, workerd, node and default, in that order', () => {
  const entry = JSON.parse(fs.readFileSync(path.join(packageDir, 'package.json'), 'utf8')).exports['.'];
  expect(Object.keys(entry)).toEqual(['types', 'workerd', 'node', 'default']);
});

describe('Node', () => {
  test('takes the entry that reads the files from disk', () => {
    expect(shipped(resolveIn())).toBe('dist/index.node.js');
  });

  test('takes the entry for workers when it is given the condition workerd, whether or not it also has node', () => {
    expect(shipped(resolveIn('--conditions=workerd'))).toBe('dist/index.js');
  });
});

describe('tsc', () => {
  // A consumer outside the repository, with the packages linked as an installer would have them: it names every public item of the entry.
  const consumer = path.join(work, 'consumer');
  const compile = (moduleKind: 'node16' | 'esnext', resolution: 'node16' | 'bundler'): string => {
    fs.mkdirSync(path.join(consumer, 'node_modules/@armuser'), { recursive: true });
    for (const name of ['node-api', 'linux', 'core']) if (!fs.existsSync(path.join(consumer, 'node_modules/@armuser', name))) fs.symlinkSync(path.join(repo, 'packages', name), path.join(consumer, 'node_modules/@armuser', name));
    fs.writeFileSync(path.join(consumer, 'package.json'), '{ "type": "module" }\n');
    fs.writeFileSync(path.join(consumer, 'consumer.ts'), [
      'import { loadAddon, unloadAddon, start, restore } from \'@armuser/node-api\';',
      'import type { LoadAddonOptions, NodeApiGuest } from \'@armuser/node-api\';',
      'const options: LoadAddonOptions = { files: { \'/usr/lib/libz.so.1\': new Uint8Array(1) }, memoryBytes: 1 << 26, env: [], stdout: (chunk: Uint8Array) => void chunk, onUncaught: null };',
      'export const exports: Promise<any> = loadAddon(new ArrayBuffer(0), options);',
      'export const end: (exports: object) => void = unloadAddon;',
      'export const lower: [typeof start, typeof restore] = [start, restore];',
      'export type Guest = NodeApiGuest;',
      '// @ts-expect-error the second argument is an options object',
      'loadAddon(new Uint8Array(0), 1);',
      '',
    ].join('\n'));
    try {
      return execFileSync(path.join(repo, 'node_modules/.bin/tsc'), ['--noEmit', '--strict', '--skipLibCheck', 'false', '--target', 'esnext', '--module', moduleKind, '--moduleResolution', resolution, '--lib', 'es2024,dom', '--types', '', '--traceResolution', 'consumer.ts'], { cwd: consumer, encoding: 'utf8' });
    } catch (e) {
      return String((e as { stdout: unknown }).stdout);
    }
  };

  test.each([['node16', 'node16'], ['esnext', 'bundler']] as const)('under module %s resolves the declarations of "." from dist/index.d.ts and finds no error', (moduleKind, resolution) => {
    const output = compile(moduleKind, resolution);
    const resolved = output.split('\n').filter((l) => l.includes('\'@armuser/node-api\' was successfully resolved'));
    expect([...new Set(resolved.map((l) => l.replace(/^.*successfully resolved to '[^']*packages\//, 'packages/').replace(/'.*$/, '')))]).toEqual(['packages/node-api/dist/index.d.ts']);
    expect(output.split('\n').filter((l) => /error TS\d+/.test(l))).toEqual([]);
  });
});
