// @module-tag standard-jit
import { expect, inject } from 'vitest';
import { wasmOps } from '../../../../tests/support/wasm_ops.ts';
import { coreTest as test } from '../fixtures.ts';
import type { AotPage, Core } from '@armuser/core';
import { core, install, installed, runLoop, stats, words, type LoopRun } from './driver.ts';

test('the integer and wasm-float modules use only the expected instructions', ({ buildBytes }) => {
  for (const kind of ['jit', 'aot']) {
    expect(wasmOps(buildBytes(`armuser_core_${kind}.wasm`))).toEqual({ float: false, relaxed: [] });
    expect(wasmOps(buildBytes(`armuser_core_${kind}_float.wasm`))).toEqual({ float: true, relaxed: [] });
  }
});

test.skipIf(!inject('jit').float)('the oracle is the interpreter without wasm-float', async ({ buildModule, oracleModule }) => {
  for (const [module, enabled] of [[oracleModule, false], [buildModule('armuser_core_aot.wasm'), false], [buildModule('armuser_core_jit_float.wasm'), true]] as const) {
    using engine = (await core(module, null)).newEngine();
    expect(engine.aotHeader().wasmFloat).toBe(enabled);
  }
});

// loop: ldr x3, [x0], #8; add x3, x3, #5; str x3, [x1], #8; subs x2, x2, #1; b.ne loop; brk #0
const CODE = Buffer.from(new Uint32Array([0xf8408403, 0x91001463, 0xf8008423, 0xf1000442, 0x54ffff81, 0xd4200000]).buffer);
const N = 4096;
const input = new Uint8Array(words(2 * N, 7).buffer);
const run = (c: Core): LoopRun => runLoop(c, CODE, input, N, 8 * N);

test.skipIf(!inject('jit').float)('a bundle recorded with or without wasm-float installs only in a build of the same kind, and the other refuses it by its header', async ({ oracleModule, buildModule }) => {
  const want = run(await core(oracleModule, null));
  const recorded = async (name: string): Promise<AotPage[]> => {
    const rec: AotPage[] = [];
    expect(run(await core(buildModule(name), 0, rec)), `the recording run of ${name}`).toEqual(want);
    expect(rec.length, 'compiled pages were recorded').toBeGreaterThan(0);
    return rec;
  };
  const float = await recorded('armuser_core_jit_float.wasm');
  const plain = await recorded('armuser_core_jit.wasm');
  expect(plain.map((p) => p.key).filter((k) => float.some((p) => p.key === k)), 'no key of one kind is one of the other').toEqual([]);
  for (const [rec, aot, matches] of [[float, 'armuser_core_aot_float.wasm', true], [plain, 'armuser_core_aot_float.wasm', false],
    [plain, 'armuser_core_aot.wasm', true], [float, 'armuser_core_aot.wasm', false]] as const) {
    const name = `${rec === float ? 'with' : 'without'} wasm-float into ${aot}`;
    const a = await installed(install(rec), buildModule(aot));
    if (!matches) {
      expect(() => run(a), name).toThrow(expect.objectContaining({ code: 'ERR_ARMUSER_MODULE', message: expect.stringMatching(/aot module 0 .*its wasmFloat is/) }));
      continue;
    }
    expect(run(a), name).toEqual(want);
    expect(stats(a).aotMatched, name).toBeGreaterThan(0);
  }
});

test('a dense page still compiles and records when only the compact access form fits', async ({ module, oracleModule, aotModule }) => {
  const insns = new Uint32Array(1024).fill(0x4c400001); // ld4 {v1.16b-v4.16b}, [x0]
  insns[0] = 0x14000001;
  insns.fill(0x4e22cc20, 1, 461); // fmla v0.4s, v1.4s, v2.4s
  insns[1023] = 0xd4200000;
  const program = (c: Core): LoopRun => runLoop(c, Buffer.from(insns.buffer), new Uint8Array(words(16, 7).buffer), 1, 8);
  const want = program(await core(oracleModule, null)), pages: AotPage[] = [];
  expect(program(await core(module, 0, pages))).toEqual(want);
  expect(pages).toHaveLength(1);
  expect(pages[0].code.byteLength).toBeLessThanOrEqual(512 * 1024);
  const aot = await installed(install(pages), aotModule);
  expect(program(aot)).toEqual(want);
  expect(stats(aot).aotMatched).toBeGreaterThan(0);
});
