// @module-tag standard-jit
// Pages recorded by the core of the other pointer width (ARMUSER_JIT_OTHER: the wasm32 core on the wasm64 preset, cmake/compiled_modules.cmake): their
// bundle is refused here by its header (jit.h, armu_aot_header), which names the width. The pages this width's core compiles and records for the same
// program do match, so the program has pages that could.
import path from 'node:path';
import { expect, inject } from 'vitest';
import { coreTest as test } from '../fixtures.ts';
import type { AotPage, Core } from '@armuser/core';
import { core, install, installed, runLoop, stats, words, type LoopRun } from './driver.ts';

// loop: ldr x3, [x0], #8; add x3, x3, #5; str x3, [x1], #8; subs x2, x2, #1; b.ne loop; brk #0
const CODE = Buffer.from(new Uint32Array([0xf8408403, 0x91001463, 0xf8008423, 0xf1000442, 0x54ffff81, 0xd4200000]).buffer);
const N = 4096;
const input = new Uint8Array(words(2 * N, 7).buffer);
const run = (c: Core): LoopRun => runLoop(c, CODE, input, N, 8 * N);

test.skipIf(!inject('jit').other)('a bundle recorded on the other width is refused by its pointer width', async ({ jit, module, oracleModule, aotModule, buildModule }) => {
  const other = jit.other;
  expect(other, 'ARMUSER_JIT_OTHER names the core of the other width').toBeTruthy();
  const want = run(await core(oracleModule, null));
  const recorded = async (module: WebAssembly.Module): Promise<AotPage[]> => {
    const rec: AotPage[] = [];
    expect(run(await core(module, 0, rec)), 'the recording run').toEqual(want);
    expect(rec.length, 'compiled pages were recorded').toBeGreaterThan(0);
    return rec;
  };
  const own = await recorded(module);
  const foreign = await recorded(buildModule(path.resolve(other)));
  expect(foreign.map((p) => p.key).filter((k) => own.some((p) => p.key === k)), 'no key of the other width is one of this width').toEqual([]);
  const a = await installed(install(own), aotModule);
  expect(run(a), 'own').toEqual(want);
  expect(stats(a).aotMatched, 'own').toBeGreaterThan(0);
  const b = await installed(install(foreign), aotModule);
  expect(() => run(b), 'other width').toThrow(expect.objectContaining({ code: 'ERR_ARMUSER_MODULE', message: expect.stringMatching(/its pointerWidth is 4, the engine's 8/) }));
});
