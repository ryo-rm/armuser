// The check of the feature wasm-relaxed-simd (crates/core/src/jit/relaxed.rs and fp/float.rs, include/armuser/jit.h) on the modules of the kinds jit_relaxed
// and aot_relaxed, run with JIT_RELAXED only (forms_fp.test.ts compares every form there). The test entry armu_test_jit_relaxed_skew makes the next check of an
// instance compare with wrong results, so that it fails in an engine that fuses, as V8 on this host does (the first test). A check that failed leaves the code of
// wasm-float, and a bundle recorded with relaxed SIMD is refused where the check failed and by a build without the feature; a restore asks again. The last test
// runs the comparison of forms_fp.test.ts for FMLA and FMLS in workerd (fp_worker.ts), which compiles no module at run time, on pages recorded here.
import fs from 'node:fs';
import { expect, test } from 'vitest';
import { loadCore, packAot, type AotPage, type Core, type Engine } from '@armuser/core';
import { jitBuilt } from '../../../../tests/support/jit.ts';
import { core, install, installed, relaxedOps, runLoop, stats, words } from './driver.ts';
import { FORMS, REC, code } from './fp_records.ts';
import { inWorkerd } from './fp_workerd.ts';

const RELAXED = 1n << 63n;
const bytes = (name: string): Buffer<ArrayBuffer> => fs.readFileSync(jitBuilt(name));
const file = (name: string): WebAssembly.Module => new WebAssembly.Module(bytes(name));
const RELAXED_JIT = file('armuser_core_jit_relaxed.wasm'), RELAXED_AOT = file('armuser_core_aot_relaxed.wasm');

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

test('the module holds the check, and V8 on this host fuses', async () => {
  expect(relaxedOps(bytes('armuser_core_jit_relaxed.wasm')), 'f32x4.relaxed_madd and relaxed_nmadd of the check').toBeGreaterThanOrEqual(2);
  expect(relaxedOps(bytes('armuser_core_aot_relaxed.wasm')), 'the installer alone has them too').toBeGreaterThanOrEqual(2);
  expect(relaxedOps(bytes('armuser_core_jit_float.wasm')), 'none without the feature').toBe(0);
  const e = (await loadCore({ module: RELAXED_JIT })).newEngine();
  expect(bit(e), 'ARMU_AOT_RELAXED_MADD').toBe(RELAXED);
  e.free();
});

test('a check that fails leaves the code of wasm-float, and a bundle with relaxed SIMD runs only where the check passed', async () => {
  const want = run(await core(null));
  const recorded = async (module: WebAssembly.Module, fails: boolean): Promise<AotPage[]> => {
    const rec: AotPage[] = [];
    const c = await core(0, rec, module);
    if (fails) skew(c, 1);
    expect(run(c), 'the recording run').toEqual(want);
    expect(rec.length, 'pages were recorded').toBeGreaterThan(0);
    return rec;
  };
  const fused = await recorded(RELAXED_JIT, false);
  const failed = await recorded(RELAXED_JIT, true);
  const plain = await recorded(file('armuser_core_jit_float.wasm'), false);
  expect(fused.reduce((n, p) => n + relaxedOps(p.code), 0), 'relaxed SIMD where the check passed').toBeGreaterThan(0);
  expect(fused[0].header.features & RELAXED).toBe(RELAXED);
  expect(failed[0].header, 'the header where the check failed is that of wasm-float').toEqual(plain[0].header);
  expect(failed.map((p) => [p.key, hex(p)]), 'and so are the pages').toEqual(plain.map((p) => [p.key, hex(p)]));
  const AOT_FLOAT = file('armuser_core_aot_float.wasm');
  for (const [rec, module, fails, runs] of [[fused, RELAXED_AOT, false, true], [fused, RELAXED_AOT, true, false], [fused, AOT_FLOAT, false, false],
    [plain, RELAXED_AOT, false, true], [plain, RELAXED_AOT, true, true], [failed, AOT_FLOAT, false, true]] as const) {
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

test('armu_jit_after_restore and armu_jit_forget_slots forget the outcome, and a restored instance asks again', async () => {
  const a = await loadCore({ module: RELAXED_JIT });
  const e = a.newEngine();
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
  const b = await loadCore({ module: RELAXED_JIT, jitSlots: 0 });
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

test('armu_jit_after_restore drops the modules installed before the snapshot where the check of the restored instance fails', async () => {
  const rec: AotPage[] = [];
  run(await core(0, rec, RELAXED_JIT));
  expect(rec.reduce((n, p) => n + relaxedOps(p.code), 0), 'the bundle holds relaxed SIMD').toBeGreaterThan(0);
  const a = await installed(install(rec), RELAXED_AOT);
  const e = a.newEngine();
  const installedIn = (c: Core): number => raw(c).x.armu_test_jit_installed(ptr(e)) as number;
  expect(installedIn(a), 'the writer installed its bundle').toBe(1);
  const snapshot = new Uint8Array(raw(a).memory.buffer).slice();
  const restored = async (fails: boolean): Promise<Core> => {
    const b = await loadCore({ module: RELAXED_AOT, jitSlots: 0 });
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

// The forms of FMLA and FMLS, the loops of each element index and aliasing recorded here, and 2^19 random records a form beside the directed ones: at least
// 2 * 2 * 2^19 lanes of a form on two lanes.
const WORKER_FORMS = Object.keys(FORMS).filter((n) => FORMS[n][3] === 'fma' || FORMS[n][3] === 'fms');
const WORKER_RANDOM = 1 << 19;
test('in workerd, the pages recorded with relaxed SIMD compute the results of the interpreter without wasm-float', async () => {
  const rec: AotPage[] = [];
  const c = await core(0, rec, RELAXED_JIT);
  for (const name of WORKER_FORMS) for (let idx = 0; idx < (FORMS[name][2] ? 4 : 1); idx++) for (let alias = 0; alias < 3; alias++) runLoop(c, code(FORMS[name], idx, alias), Buffer.alloc(16 * REC), 16, 16 * 48);
  expect(rec.reduce((n, p) => n + relaxedOps(p.code), 0), 'the recorded pages have relaxed SIMD').toBeGreaterThan(0);
  const bundles = packAot(rec, { maxPages: 16 });
  const report = inWorkerd(jitBuilt('armuser_core_aot_relaxed.wasm'), bundles, `return compare(oracle, aot, bundles, ${JSON.stringify(WORKER_FORMS)}, ${WORKER_RANDOM}, true);`) as
    { fused: boolean; lanes: Record<string, number> };
  expect(report.fused).toBe(true);
  expect(Object.keys(report.lanes)).toEqual(WORKER_FORMS);
  for (const n of WORKER_FORMS) expect(report.lanes[n], n).toBeGreaterThanOrEqual(2e6);
});
