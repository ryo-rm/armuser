import { expect, inject } from 'vitest';
import { wasmOps } from '../../../../tests/support/wasm_ops.ts';
import { coreTest as test } from '../fixtures.ts';
import { loadCore, type AotPage, type Core, type Engine } from '@armuser/core';
import { core, install, installed, runLoop, stats, words } from './driver.ts';

const RELAXED = 1n << 63n;

// What the tests reach below the package's API: the exports of the module and the address of an engine.
type Raw = { x: Record<string, (...a: unknown[]) => unknown>; memory: WebAssembly.Memory; wide: boolean; malloc(n: number): number; big(n: number): number | bigint };
const raw = (c: Core): Raw => c as unknown as Raw;
const ptr = (e: Engine): number | bigint => (e as unknown as { ptr: number | bigint }).ptr;
const skew = (c: Core, s: number): void => void raw(c).x.armu_test_jit_relaxed_skew(s);
const bit = (e: Engine): bigint => e.aotHeader().features & RELAXED;

// mov x5, #16; msr fpsr, x5 (FPSR.IXC, which compiled code needs to complete FP forms itself); loop: ldr q1, [x0]; ldr q2, [x0, #16]; ldr q0, [x0, #32];
// fmla v0.4s, v1.4s, v2.4s; fmls v0.4s, v1.4s, v2.s[1]; str q0, [x1]; add x0, x0, #48; add x1, x1, #16; subs x2, x2, #1; b.ne loop; brk #0
const LOOP = [0x3dc00001, 0x3dc00402, 0x3dc00800, 0x4e22cc20, 0x4fa25020, 0x3d800020, 0x9100c000, 0x91004021, 0xf1000442];
const CODE = Buffer.from(new Uint32Array([0xd2800205, 0xd51b4425, ...LOOP, (0x54000001 | ((-LOOP.length & 0x7ffff) << 5)) >>> 0, 0xd4200000]).buffer);
const N = 4096;
// Singles between 2^-7 and 2^8 of either sign: results inside the normal range, which compiled code completes.
const input = new Uint8Array(words(12 * N, 3).map((x) => ((x & 0x807fffff) | ((120 + ((x >>> 23) & 15)) << 23)) >>> 0).buffer);
const run = (c: Core): Buffer => runLoop(c, CODE, input, N, 16 * N).out;
const hex = (p: AotPage): string => Buffer.from(p.code).toString('hex');

test.skipIf(!inject('jit').relaxed)('the module holds the check, and V8 on this host fuses', async ({ module, aotModule, buildModule, buildBytes }) => {
  for (const kind of ['jit', 'aot']) {
    expect(wasmOps(buildBytes(`armuser_core_${kind}_relaxed.wasm`)).relaxed).toEqual([0x105, 0x106]);
  }
  for (const [input, expected] of [[module, RELAXED], [aotModule, RELAXED], [buildModule('armuser_core_jit_float.wasm'), 0n]] as const) {
    using e = (await loadCore({ module: input })).newEngine();
    expect(bit(e), 'ARMU_AOT_RELAXED_MADD').toBe(expected);
  }
});

test.skipIf(!inject('jit').relaxed)('a check that fails leaves the code of wasm-float, and a bundle with relaxed SIMD runs only where the check passed', async ({ module: jitModule, aotModule, oracleModule, buildModule }) => {
  const want = run(await core(oracleModule, null));
  const recorded = async (module: WebAssembly.Module, fails: boolean): Promise<AotPage[]> => {
    const rec: AotPage[] = [];
    const c = await core(module, 0, rec);
    if (fails) skew(c, 1);
    expect(run(c), 'the recording run').toEqual(want);
    expect(rec.length, 'pages were recorded').toBeGreaterThan(0);
    return rec;
  };
  const fused = await recorded(jitModule, false);
  const failed = await recorded(jitModule, true);
  const plain = await recorded(buildModule('armuser_core_jit_float.wasm'), false);
  expect(wasmOps(...fused.map(p => p.code)).relaxed).toEqual([0x105, 0x106]);
  for (const pages of [failed, plain]) expect(wasmOps(...pages.map(p => p.code)).relaxed).toEqual([]);
  expect(fused[0].header.features & RELAXED).toBe(RELAXED);
  expect(failed[0].header, 'the header where the check failed is that of wasm-float').toEqual(plain[0].header);
  expect(failed.map((p) => [p.key, hex(p)]), 'and so are the pages').toEqual(plain.map((p) => [p.key, hex(p)]));
  const AOT_FLOAT = buildModule('armuser_core_aot_float.wasm');
  for (const [rec, module, fails, runs] of [[fused, aotModule, false, true], [fused, aotModule, true, false], [fused, AOT_FLOAT, false, false],
    [plain, aotModule, false, true], [plain, aotModule, true, true], [failed, AOT_FLOAT, false, true]] as const) {
    const name = `${rec === fused ? 'relaxed' : 'plain'} pages into ${module === AOT_FLOAT ? 'aot_float' : 'aot_relaxed'}${fails ? ' whose check fails' : ''}`;
    const a = await installed(install(rec), module);
    if (fails) skew(a, 1);
    if (!runs) {
      expect(() => run(a), name).toThrow(expect.objectContaining({ code: 'ERR_ARMUSER_MODULE', message: expect.stringMatching(/aot module 0 .*its features is/) }));
      continue;
    }
    expect(run(a), name).toEqual(want);
    expect(stats(a).aotMatched, name).toBeGreaterThan(0);
  }
});

test.skipIf(!inject('jit').relaxed)('armu_jit_after_restore and armu_jit_forget_slots forget the outcome, and a restored instance asks again', async ({ module }) => {
  const a = await loadCore({ module });
  using e = a.newEngine();
  expect(bit(e)).toBe(RELAXED);
  skew(a, 1);
  expect(bit(e), 'the outcome holds for the instance').toBe(RELAXED);
  e.afterRestore();
  expect(bit(e), 'asked again after armu_jit_after_restore').toBe(0n);
  skew(a, 0);
  expect(bit(e), 'the outcome holds for the instance').toBe(0n);
  raw(a).x.armu_jit_forget_slots();
  expect(bit(e), 'asked again after armu_jit_forget_slots').toBe(RELAXED);
  // The memory of a, whose outcome is "fused", written into a fresh instance whose next check fails: armu_jit_after_restore drops the outcome of the snapshot.
  const snapshot = new Uint8Array(raw(a).memory.buffer).slice();
  const b = await loadCore({ module, jitSlots: 0 });
  const mem = raw(b).memory;
  const grow = (snapshot.length - mem.buffer.byteLength) / 65536;
  if (grow > 0) mem.grow((raw(b).wide ? BigInt(grow) : grow) as number);
  new Uint8Array(mem.buffer).set(snapshot);
  skew(b, 1);
  const out = raw(b).malloc(32);
  const header = (): bigint => {
    expect(raw(b).x.armu_aot_header(ptr(e), raw(b).big(out))).toBe(0);
    return new DataView(mem.buffer).getBigUint64(out + 16, true) & RELAXED;
  };
  expect(header(), 'the outcome of the snapshot before armu_jit_after_restore').toBe(RELAXED);
  expect(raw(b).x.armu_jit_after_restore(ptr(e))).toBe(0);
  expect(header(), 'asked again in the restored instance').toBe(0n);
});

test.skipIf(!inject('jit').relaxed)('armu_jit_after_restore drops the modules installed before the snapshot where the check of the restored instance fails', async ({ module, aotModule }) => {
  const rec: AotPage[] = [];
  run(await core(module, 0, rec));
  expect(wasmOps(...rec.map(p => p.code)).relaxed).toEqual([0x105, 0x106]);
  expect(rec[0].header.features & RELAXED).toBe(RELAXED);
  const a = await installed(install(rec), aotModule);
  using e = a.newEngine();
  const installedIn = (c: Core): number => raw(c).x.armu_test_jit_installed(ptr(e)) as number;
  expect(installedIn(a), 'the writer installed its bundle').toBe(1);
  const snapshot = new Uint8Array(raw(a).memory.buffer).slice();
  const restored = async (fails: boolean): Promise<Core> => {
    const b = await loadCore({ module: aotModule, jitSlots: 0 });
    const mem = raw(b).memory;
    const grow = (snapshot.length - mem.buffer.byteLength) / 65536;
    if (grow > 0) mem.grow((raw(b).wide ? BigInt(grow) : grow) as number);
    new Uint8Array(mem.buffer).set(snapshot);
    if (fails) skew(b, 1);
    return b;
  };
  const same = await restored(false);
  expect(installedIn(same), 'the snapshot holds the index').toBe(1);
  expect(raw(same).x.armu_jit_after_restore(ptr(e))).toBe(0);
  expect(installedIn(same), 'kept where the check of the restored instance passes').toBe(1);
  const other = await restored(true);
  expect(raw(other).x.armu_jit_after_restore(ptr(e))).toBe(0);
  expect(installedIn(other), 'dropped where it fails').toBe(0);
});
