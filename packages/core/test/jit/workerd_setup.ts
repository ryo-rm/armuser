import fs from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { packAot, type AotPage } from '@armuser/core';
import type { TestProject } from 'vitest/node';
import { wasmOps } from '../../../../tests/support/wasm_ops.ts';
import { jitBuild } from '../../../../tests/support/projects.ts';
import { core, runLoop } from './driver.ts';
import { FORMS, REC, code } from './fp_records.ts';
import { INTEGER_RECORD, integerInput, integerLoop } from './loop.ts';

declare module 'vitest' {
  interface ProvidedContext { recorded: { oracle: string; aot: string; bundles: string[]; ops: ReturnType<typeof wasmOps>; pages: number; relaxed: boolean } }
}

export default async function setup(project: TestProject) {
  const { dir, relaxed } = jitBuild(process.env);
  const suffix = relaxed ? 'relaxed' : 'float';
  const rec: AotPage[] = [];
  const c = await core(new WebAssembly.Module(fs.readFileSync(path.join(dir, `armuser_core_jit_${suffix}.wasm`))), 0, rec);
  for (const form of Object.values(FORMS)) {
    if (relaxed && form[3] !== 'fma' && form[3] !== 'fms') continue;
    for (let idx = 0; idx < (form[2] ? 4 : 1); idx++) for (let alias = 0; alias < 3; alias++) {
      runLoop(c, code(form, idx, alias), Buffer.alloc(16 * REC), 16, 16 * 48);
    }
  }
  const n = 1 << 16;
  if (!relaxed) runLoop(c, integerLoop(), integerInput(n), n, n * INTEGER_RECORD);
  using cleanup = new DisposableStack();
  const out = cleanup.use(fs.mkdtempDisposableSync(path.join(tmpdir(), 'armuser-bundles-'))).path;
  const bundles = packAot(rec, { maxPages: 16 }).map((b, i) => {
    const file = path.join(out, `bundle${i}.wasm`);
    fs.writeFileSync(file, b);
    return file;
  });
  project.provide('recorded', { oracle: path.join(dir, 'armuser_core_aot.wasm'), aot: path.join(dir, `armuser_core_aot_${suffix}.wasm`), bundles, ops: wasmOps(...rec.map(page => page.code)), pages: rec.length, relaxed });
  const files = cleanup.move();
  return () => files.dispose();
}
