import fs from 'node:fs';
import { createRequire } from 'node:module';
import os from 'node:os';
import path from 'node:path';
import type { TestProject } from 'vitest/node';
import { childRunner } from '../../../tests/support/child.ts';
import { built } from '../../../tests/support/built.ts';
import { CXX_PACKAGES, NODE_SOURCE, NODE_SOURCE_DIR, pinned } from '../../../tests/support/pinned.ts';
import { muslRoot, unpackPackages } from './sysroot.ts';

const SUITES = ['js-native-api', 'node-api'];

export interface Row { key: string; dir: string; file: string; unbuilt: string | undefined }
declare module 'vitest' {
  interface ProvidedContext {
    nodeSuite: { root: string; rows: Row[]; unbuilt: Record<string, string>; addonFiles: string[] };
  }
}

const addons = built('node-api-tests');
const unbuilt: Record<string, string> = JSON.parse(fs.readFileSync(path.join(addons, 'unbuilt.json'), 'utf8'));

export default async function setup(project: TestProject) {
  const runChild = childRunner();
  using cleanup = new DisposableStack();
  const work = fs.realpathSync(cleanup.use(fs.mkdtempDisposableSync(path.join(os.tmpdir(), 'armuser-node-tests-'))).path);
  const src = path.join(work, 'src'), root = path.join(work, 'root'), sysroot = path.join(work, 'sysroot');
  fs.mkdirSync(src);
  await runChild('tar', ['-xzf', pinned(NODE_SOURCE), '-C', src, '--strip-components=1', ...[...SUITES.map((s) => `test/${s}`), 'test/common', 'test/fixtures/sea/addon'].map((d) => `${NODE_SOURCE_DIR}/${d}`)]);
  await unpackPackages(sysroot, CXX_PACKAGES, runChild);
  muslRoot(root);
  fs.mkdirSync(path.join(root, 'usr/lib'), { recursive: true });
  fs.copyFileSync(createRequire(import.meta.url).resolve('@armuser/node-api/libnode_api.so'), path.join(root, 'usr/lib/libnode_api.so'));
  for (const name of ['libgcc_s.so.1', 'libstdc++.so.6']) fs.copyFileSync(path.join(sysroot, 'usr/lib', name), path.join(root, 'usr/lib', name));
  fs.copyFileSync(path.join(addons, 'libuv_threads.so'), path.join(root, 'usr/lib/libuv_threads.so'));

  const rows: Row[] = [];
  for (const suite of SUITES) {
    for (const name of fs.readdirSync(path.join(src, 'test', suite)).sort()) {
      const dir = path.join(src, 'test', suite, name);
      if (!fs.existsSync(path.join(dir, 'binding.gyp'))) continue;
      for (const target of fs.existsSync(path.join(addons, suite, name)) ? fs.readdirSync(path.join(addons, suite, name)) : []) {
        for (const out of [path.join(dir, 'build/Release'), path.join(root, dir, 'build/Release')]) {
          fs.mkdirSync(out, { recursive: true });
          fs.copyFileSync(path.join(addons, suite, name, target), path.join(out, target));
        }
      }
      const files = fs.readdirSync(dir).filter((f) => /^test.*\.js$/.test(f)).sort();
      const required = new Set(files.flatMap((f) => [...fs.readFileSync(path.join(dir, f), 'utf8').matchAll(/require\('\.\/([\w.-]+?)(?:\.js)?'\)/g)].map((m) => `${m[1]}.js`)));
      const reason = Object.entries(unbuilt).find(([key]) => key.startsWith(`${suite}/${name}/`))?.[1];
      for (const file of files.filter((f) => !required.has(f))) rows.push({ key: `${suite}/${name}/${file}`, dir, file, unbuilt: reason });
    }
  }
  project.provide('nodeSuite', { root, rows, unbuilt, addonFiles: SUITES.flatMap((suite) =>
    fs.readdirSync(path.join(addons, suite)).flatMap((name) => fs.readdirSync(path.join(addons, suite, name)).map((file) => path.join(suite, name, file)))) });
  const files = cleanup.move();
  return () => files.dispose();
}
