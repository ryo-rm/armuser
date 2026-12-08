// The modules built with the feature wasm-float against those built without it (cmake/compiled_modules.cmake, run with JIT_FLOAT only): the oracle
// of the comparisons (driver.ts) has no floating-point instruction, so its results are the integer kernels'; and the bundle of the pages one build
// records is refused by the other, since the feature is part of the header a bundle carries (jit.h, armu_aot_header), even where their code is the same.
import fs from 'node:fs';
import { expect, test } from 'vitest';
import type { AotPage, Core } from '@armuser/core';
import { jitBuilt } from '../../../../tests/support/jit.ts';
import { floatInstructions, total } from '../../../../tests/support/wasm_ops.ts';
import { core, install, installed, oracleFile, runLoop, stats, words, type LoopRun } from './driver.ts';

const file = (name: string): WebAssembly.Module => new WebAssembly.Module(fs.readFileSync(jitBuilt(name)));
const ops = (name: string): number => total(floatInstructions(fs.readFileSync(jitBuilt(name))));

test('the oracle is the interpreter without wasm-float', () => {
  expect(total(floatInstructions(fs.readFileSync(oracleFile))), 'floating-point instructions of the oracle').toBe(0);
  expect(ops('armuser_core_aot.wasm'), 'of the installer without wasm-float').toBe(0);
  expect(ops('armuser_core_jit_float.wasm'), 'of the module with wasm-float (fp/float.rs)').toBeGreaterThan(0);
});

// loop: ldr x3, [x0], #8; add x3, x3, #5; str x3, [x1], #8; subs x2, x2, #1; b.ne loop; brk #0
const CODE = Buffer.from(new Uint32Array([0xf8408403, 0x91001463, 0xf8008423, 0xf1000442, 0x54ffff81, 0xd4200000]).buffer);
const N = 4096;
const input = new Uint8Array(words(2 * N, 7).buffer);
const run = (c: Core): LoopRun => runLoop(c, CODE, input, N, 8 * N);

test('a bundle recorded with or without wasm-float installs only in a build of the same kind, and the other refuses it by its header', async () => {
  const want = run(await core(null));
  const recorded = async (name: string): Promise<AotPage[]> => {
    const rec: AotPage[] = [];
    expect(run(await core(0, rec, file(name))), `the recording run of ${name}`).toEqual(want);
    expect(rec.length, 'compiled pages were recorded').toBeGreaterThan(0);
    return rec;
  };
  const float = await recorded('armuser_core_jit_float.wasm');
  const plain = await recorded('armuser_core_jit.wasm');
  expect(plain.map((p) => p.key).filter((k) => float.some((p) => p.key === k)), 'no key of one kind is one of the other').toEqual([]);
  for (const [rec, aot, matches] of [[float, 'armuser_core_aot_float.wasm', true], [plain, 'armuser_core_aot_float.wasm', false],
    [plain, 'armuser_core_aot.wasm', true], [float, 'armuser_core_aot.wasm', false]] as const) {
    const name = `${rec === float ? 'with' : 'without'} wasm-float into ${aot}`;
    const a = await installed(install(rec), file(aot));
    if (!matches) {
      expect(() => run(a), name).toThrow(expect.objectContaining({ code: 'ERR_ARMUSER_MODULE', message: expect.stringMatching(/aot module 0 .*its wasmFloat is/) }));
      continue;
    }
    expect(run(a), name).toEqual(want);
    expect(stats(a).aotMatched, name).toBeGreaterThan(0);
  }
});
