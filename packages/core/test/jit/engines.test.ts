// The state of compiled code is the engine's own (include/armuser/jit.h): engines of one module instance with different settings, the calls
// that forget compiled code (armu_jit_disable, armu_aot_clear, armu_jit_after_restore) and their refusal while a cpu runs, the release of a
// page's slot when the page is freed, and max_code_bytes. The slots are the instance's, in the range of the function table the loader reserved
// (armu_jit_slots): code lies in it alone, a full range leaves pages interpreted, no range refuses compiled code, and a restore takes the range
// of the restored instance. The program is a loop whose every iteration goes from one page to the other and back,
// so that compiled code links the two pages; every run ends as the interpreter's.
import { describe, expect, test } from 'vitest';
import { loadCore, type AotPage, type Core, type Engine, type EngineOptions, type JitStats } from '@armuser/core';
import { install, jitModule } from './driver.ts';

const CODE = 0x10000, P1 = 0x11000, ROUNDS = 5000;
const RWX = { read: true, write: true, execute: true };
// P0: subs x21, x21, #1; b.eq end; b P1; end: brk #0. P1: add x12, x12, #1; b P0.
const PAGE0 = new Uint8Array(new Uint32Array([0xf10006b5, 0x54000040, 0x140003fe, 0xd4200000]).buffer);
const PAGE1 = new Uint8Array(new Uint32Array([0x9100058c, 0x17fffbff]).buffer);

// What the tests reach below the package's API: the exports of the module, and the addresses of an engine and a cpu.
type Raw = { x: Record<string, (...a: unknown[]) => unknown> & { __indirect_function_table: WebAssembly.Table }; memory: WebAssembly.Memory; wide: boolean; malloc(n: number): number; big(n: number): number | bigint };
const raw = (core: Core): Raw => core as unknown as Raw;
const ptr = (o: Engine | object): number | bigint => (o as { ptr: number | bigint }).ptr;
const call = (core: Core, name: string, ...a: unknown[]): number => raw(core).x[name](...a) as number;

function load(e: Engine): void {
  e.map(CODE, 0x2000, RWX);
  e.write(CODE, PAGE0);
  e.write(P1, PAGE1);
}
// A run of the loop on a cpu of e from the start: x12 at the end, which is ROUNDS - 1.
function loop(e: Engine): bigint {
  const cpu = e.newCpu();
  try {
    cpu.state.setX(21, BigInt(ROUNDS));
    cpu.state.pc = BigInt(CODE);
    const ev = cpu.run();
    expect(ev).toEqual({ kind: 'fault', fault: 'brk', protection: false, addr: BigInt(CODE + 12), size: 0, insn: 0xd4200000 });
    return cpu.state.x(12);
  } finally {
    cpu.free();
  }
}
function engine(core: Core, opts: EngineOptions): Engine {
  const e = core.newEngine(opts);
  load(e);
  return e;
}
const WANT = BigInt(ROUNDS - 1);

describe('engines of one instance', () => {
  test('keep their own settings and counters', async () => {
    const core = await loadCore({ module: jitModule });
    const a = engine(core, { jit: { threshold: 0 } }), b = engine(core, {}), c = engine(core, { jit: { threshold: 0, maxCodeBytes: 1 } });
    for (const e of [a, b, c, a, b, c]) expect(loop(e)).toBe(WANT);
    const [sa, sb, sc] = [a, b, c].map((e) => e.jitStats());
    expect(sa.pagesCompiled, 'the compiling engine compiled both pages').toBe(2);
    expect(sa.links, 'its code links the pages').toBeGreaterThan(0);
    expect(sb.pagesCompiled + sb.entries + sb.aotLookups, 'the interpreting engine has no compiled code').toBe(0);
    expect(sc.pagesCompiled, 'the engine with a limit of one byte compiled nothing').toBe(0);
    expect(sc.pagesOverBudget).toBeGreaterThan(0);
    for (const e of [a, b, c]) e.free();
  });

  test('install their own modules', async () => {
    const core = await loadCore({ module: jitModule });
    const pages: AotPage[] = [];
    const r = engine(core, { jit: { threshold: 0 }, aotRecord: (p) => pages.push(p) });
    expect(loop(r)).toBe(WANT);
    r.free();
    expect(pages.length).toBe(2);
    const aot = install(pages);
    // b compiles, so it would run any installed code it found for its pages.
    const a = engine(core, { aot }), b = engine(core, { jit: { threshold: 0 } });
    expect(loop(a)).toBe(WANT);
    expect(loop(b)).toBe(WANT);
    expect(a.jitStats().aotMatches, 'the installing engine ran its modules').toBe(2);
    const sb = b.jitStats();
    expect(sb.aotLookups + sb.aotMatches, 'the other engine found nothing installed').toBe(0);
    expect(sb.pagesCompiled, 'it compiled its pages').toBe(2);
    a.free();
    b.free();
  });
});

describe('forgetting compiled code', () => {
  test('enable, disable and enable again', async () => {
    const core = await loadCore({ module: jitModule });
    const e = engine(core, { jit: { threshold: 0 } });
    expect(loop(e)).toBe(WANT);
    const s1 = e.jitStats();
    expect(s1.livePages).toBe(2);
    expect(s1.links).toBeGreaterThan(0);
    e.jitDisable();
    const s2 = e.jitStats();
    expect(s2.livePages, 'disable released every page').toBe(0);
    expect(s2.pagesReleased).toBe(s1.pagesReleased + 2);
    expect(loop(e)).toBe(WANT);
    expect(e.jitStats().entries, 'no compiled code ran after disable').toBe(s1.entries);
    e.jitEnable();
    expect(loop(e)).toBe(WANT);
    const s3 = e.jitStats();
    expect(s3.pagesCompiled, 'the pages were compiled again').toBe(s1.pagesCompiled + 2);
    expect(s3.links).toBeGreaterThan(s1.links);
    e.free();
  });

  test('aot clear', async () => {
    const core = await loadCore({ module: jitModule });
    const pages: AotPage[] = [];
    const r = engine(core, { jit: { threshold: 0 }, aotRecord: (p) => pages.push(p) });
    loop(r);
    r.free();
    const e = engine(core, { aot: install(pages) });
    expect(loop(e)).toBe(WANT);
    const s1 = e.jitStats();
    expect(s1.aotLoads).toBe(1);
    expect(s1.links).toBeGreaterThan(0);
    e.aotClear();
    expect(loop(e)).toBe(WANT);
    const s2 = e.jitStats();
    expect(s2.entries, 'no installed code ran after the clear').toBe(s1.entries);
    expect(s2.aotLookups, 'nothing was looked up').toBe(s1.aotLookups);
    e.free();
  });

  test('every call that forgets is refused while a cpu of the engine runs', async () => {
    const core = await loadCore({ module: jitModule });
    const got: Record<string, string> = {};
    let e: Engine | null = null;
    const code = (f: () => void): string => {
      try {
        f();
        return 'ok';
      } catch (error) {
        return (error as { code?: string }).code ?? 'other';
      }
    };
    // armu_jit_recorded is called from the run.
    e = engine(core, {
      jit: { threshold: 0 },
      aotRecord: () => {
        const x = e as Engine;
        got.enable = code(() => x.jitEnable());
        got.disable = code(() => x.jitDisable());
        got.install = code(() => x.aotInstall([]));
        got.clear = code(() => x.aotClear());
        got.afterRestore = code(() => x.afterRestore());
      },
    });
    expect(loop(e)).toBe(WANT);
    const B = 'ERR_ARMUSER_BUSY';
    expect(got).toEqual({ enable: B, disable: B, install: B, clear: B, afterRestore: B });
    expect(e.jitStats().pagesCompiled).toBe(2);
    e.free();
  });
});

test('a page releases its slot when it is freed, and the slot is named again', async () => {
  const core = await loadCore({ module: jitModule, jitSlots: 2 });
  const e = engine(core, { jit: { threshold: 0 } });
  expect(loop(e)).toBe(WANT);
  expect(e.jitStats().livePages).toBe(2);
  e.unmap(CODE, 0x2000);
  load(e);
  expect(loop(e)).toBe(WANT);
  const s = e.jitStats();
  expect(s.pagesReleased, 'the freed pages released their slots').toBe(2);
  expect(s.pagesCompiled).toBe(4);
  expect(s.livePages).toBe(2);
  expect(s.pagesNoSlot, 'the new pages took the two slots the freed ones gave back').toBe(0);
  e.free();
});

// Without shared memory the entries of the engine's cpus into a page add up (jit.h, threshold); tests/unit/test_threads.cpp has the cpus of the
// build with shared memory, which count their own.
test('a page is compiled after threshold entries, those of all cpus together', async () => {
  const core = await loadCore({ module: jitModule });
  const e = core.newEngine({ jit: { threshold: 3 } });
  // P0: b P1. P1: brk #0. A run from P0 enters each page once and stops in P1.
  e.map(CODE, 0x2000, RWX);
  e.write(CODE, new Uint8Array(new Uint32Array([0x14000400]).buffer));
  e.write(P1, new Uint8Array(new Uint32Array([0xd4200000]).buffer));
  const [a, b] = [e.newCpu(), e.newCpu()];
  const enter = (cpu: typeof a): void => {
    cpu.state.pc = BigInt(CODE);
    expect(cpu.run()).toMatchObject({ kind: 'fault', addr: BigInt(P1) });
  };
  enter(a);
  enter(b);
  enter(a);
  expect(e.jitStats().pagesCompiled, 'three entries').toBe(0);
  enter(b);
  expect(e.jitStats().pagesCompiled, 'the fourth').toBe(2);
  a.free();
  b.free();
  e.free();
});

// The entries of the table, each as null or the function it holds.
const entries = (t: WebAssembly.Table, wide: boolean, from: number, to: number): unknown[] =>
  Array.from({ length: to - from }, (_, k) => t.get((wide ? BigInt(from + k) : from + k) as number));

describe('the range of slots', () => {
  test('holds every slot compiled code takes, at the end of the table', async () => {
    const core = await loadCore({ module: jitModule, jitSlots: 16 });
    const t = raw(core).x.__indirect_function_table, end = Number(t.length), first = end - 16, wide = raw(core).wide;
    const own = entries(t, wide, 0, first);
    const e = engine(core, { jit: { threshold: 0 } });
    const cpu = e.newCpu();
    cpu.state.setX(21, BigInt(ROUNDS));
    cpu.state.pc = BigInt(CODE);
    expect(cpu.run({ budget: 2000 }).kind).toBe('yield');
    expect(e.jitStats().livePages).toBe(2);
    expect(Number(t.length), 'the table did not grow').toBe(end);
    expect(entries(t, wide, 0, first), 'the module\'s own entries stay').toEqual(own);
    expect(entries(t, wide, first, end).filter((f) => f !== null).length, 'the two pages are in the range').toBe(2);
    cpu.free();
    e.free();
    expect(entries(t, wide, first, end).every((f) => f === null)).toBe(true);
  });

  test('leaves a page interpreted when every slot is taken', async () => {
    const core = await loadCore({ module: jitModule, jitSlots: 1 });
    const e = engine(core, { jit: { threshold: 0 } });
    expect(loop(e)).toBe(WANT);
    const s = e.jitStats();
    expect(s.pagesCompiled, 'one page has the slot').toBe(1);
    expect(s.pagesNoSlot, 'the other stays interpreted').toBeGreaterThan(0);
    expect(s.pagesRefused).toBe(0);
    e.free();
  });

  test('counts a page that finds no slot once, whether installed code or the compiler wants it', async () => {
    const pages: AotPage[] = [];
    const r = engine(await loadCore({ module: jitModule }), { jit: { threshold: 0 }, aotRecord: (p) => pages.push(p) });
    expect(loop(r)).toBe(WANT);
    r.free();
    expect(pages.length).toBe(2);
    // The installed module holds both pages and needs two slots, of which there is one; the engine compiles as well, into that one.
    const e = engine(await loadCore({ module: jitModule, jitSlots: 1 }), { aot: install(pages, 2), jit: { threshold: 0 } });
    expect(loop(e)).toBe(WANT);
    const s = e.jitStats();
    expect(s.aotMatches, 'installed code was found for both pages').toBe(2);
    expect(s.pagesCompiled, 'one page took the slot').toBe(1);
    expect(s.pagesNoSlot, 'the other found none, and is counted once').toBe(1);
    e.free();
  });

  test('is needed before compiled code, and is given once', async () => {
    const core = await loadCore({ module: jitModule, jitSlots: 0 });
    const t = raw(core).x.__indirect_function_table;
    const state = (f: () => unknown): void => expect(f).toThrow(expect.objectContaining({ code: 'ERR_ARMUSER_STATE' }));
    state(() => core.newEngine({ jit: { threshold: 0 } }));
    const plain = engine(core, {});
    state(() => plain.jitEnable());
    const entry = raw(core).malloc(24);
    new Uint8Array(raw(core).memory.buffer, entry, 24).fill(0);
    expect(call(core, 'armu_aot_install', ptr(plain), raw(core).big(entry), 1), 'armu_aot_install refuses').toBe(-4105);
    plain.free();
    const first = Number(t.grow((raw(core).wide ? 4n : 4) as number));
    expect(call(core, 'armu_jit_slots', 0, 4), 'slot 0 is no slot').toBe(-4097);
    expect(call(core, 'armu_jit_slots', first, 0)).toBe(-4097);
    expect(call(core, 'armu_jit_slots', 0xfffffffe, 4), 'a range past the last index').toBe(-4097);
    expect(call(core, 'armu_jit_slots', first, 4)).toBe(0);
    expect(call(core, 'armu_jit_slots', first, 4), 'the instance has its range').toBe(-4100);
    const e = engine(core, { jit: { threshold: 0 } });
    expect(loop(e)).toBe(WANT);
    expect(e.jitStats().pagesCompiled).toBe(2);
    e.free();
  });
});

test('max_code_bytes bounds the emitted bytes of the live pages', async () => {
  const core = await loadCore({ module: jitModule });
  const full = engine(core, { jit: { threshold: 0 } });
  loop(full);
  const all = full.jitStats();
  full.free();
  const e = engine(core, { jit: { threshold: 0, maxCodeBytes: all.codeBytes - 1 } });
  expect(loop(e)).toBe(WANT);
  const s: JitStats = e.jitStats();
  expect(s.pagesCompiled, 'one page fits, the other does not').toBe(1);
  expect(s.pagesOverBudget).toBeGreaterThan(0);
  expect(s.codeBytes).toBeLessThanOrEqual(all.codeBytes - 1);
  e.free();
});

// The whole memory of one instance, written into a fresh instance of the same module, as a snapshot is: the slots the first instance filled are
// empty in the second, and armu_jit_after_restore makes the engine compile its pages again there, in the range of the second instance, which
// holds entries of its own where the first had its range.
test('a copy of the memory in a fresh instance runs after armu_jit_after_restore, in the range of that instance', async () => {
  const a = await loadCore({ module: jitModule, jitSlots: 8 });
  const writer = Number(raw(a).x.__indirect_function_table.length) - 8;
  const e = engine(a, { jit: { threshold: 0 } });
  const cpu = e.newCpu();
  cpu.state.setX(21, BigInt(ROUNDS));
  cpu.state.pc = BigInt(CODE);
  expect(cpu.run({ budget: 2000 }).kind).toBe('yield');
  expect(e.jitStats().livePages).toBe(2);
  const out = raw(a).malloc(176);
  const bytes = new Uint8Array(raw(a).memory.buffer).slice();
  const b = await loadCore({ module: jitModule, jitSlots: 0 });
  const t = raw(b).x.__indirect_function_table, wide = raw(b).wide, n = (k: number): number => (wide ? BigInt(k) : k) as number;
  t.grow(n(writer + 8 - Number(t.length)), raw(b).x.armu_version);
  const first = Number(t.grow(n(8)));
  const own = entries(t, wide, 0, first);
  const mem = raw(b).memory;
  const grow = (bytes.length - mem.buffer.byteLength) / 65536;
  if (grow > 0) mem.grow((raw(b).wide ? BigInt(grow) : grow) as number);
  new Uint8Array(mem.buffer).set(bytes);
  expect(call(b, 'armu_jit_after_restore', ptr(e))).toBe(0);
  expect(call(b, 'armu_jit_slots', first, 8), 'the restored instance takes its own range').toBe(0);
  const ev = (cpu as unknown as { event: number }).event;
  expect(call(b, 'armu_cpu_run', ptr(cpu), 0n, 0, raw(b).big(ev))).toBe(0);
  const v = new DataView(mem.buffer);
  expect(v.getUint32(ev, true), 'the run ended at the brk').toBe(4);
  expect(v.getBigUint64((cpu as unknown as { stateAt: number }).stateAt + 12 * 8, true)).toBe(WANT);
  v.setUint32(out, 176, true);
  expect(call(b, 'armu_jit_stats', ptr(e), raw(b).big(out))).toBe(0);
  const at = (k: number): number => Number(v.getBigUint64(out + 8 + 8 * k, true));
  expect(at(3), 'the old instance\'s slots were forgotten').toBe(2);
  expect(at(4), 'both pages were compiled again in the new instance').toBe(2);
  expect(at(1), 'no page was refused').toBe(0);
  expect(entries(t, wide, 0, first), 'the entries of the new instance stay').toEqual(own);
  expect(entries(t, wide, first, first + 8).filter((f) => f !== null).length, 'the pages are in its range').toBe(2);
});
