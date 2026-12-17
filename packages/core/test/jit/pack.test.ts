// @module-tag standard-jit
// Bundles of code compiled ahead of time (packAot, readAot; include/armuser/jit.h, armu_aot_header and armu_aot_compare): their bytes do not depend
// on the order the pages were recorded in, they split by the caller's bound, every split runs as the interpreter, a module that is not a bundle
// of this build and these settings is refused by name, a host that cannot compile bytes runs from compiled modules alone, and code compiled from
// decoded words older than the bytes of its page is not recorded. The program of most tests is a chain of pages, each adding to x1 and folding it into x2 before it branches to the next; the last ends at a brk.
import { describe, expect, vi } from 'vitest';
import { loadCore, packAot, readAot, type AotPage, type Core, type EngineOptions, type JitStats } from '@armuser/core';
import { coreTest as test } from '../fixtures.ts';
import { aotSection, withIndex, withoutIndex } from '../../../../tests/support/aot.ts';

const CODE = 0x10000, N = 12;
const program = new Uint32Array(1024 * N);
for (let k = 0; k < N; k++) {
  program[1024 * k] = 0x91000021 | ((k + 1) << 10); // add x1, x1, #(k + 1)
  program[1024 * k + 1] = 0xca010042; // eor x2, x2, x1
  program[1024 * k + 2] = k === N - 1 ? 0xd4200000 : 0x14000000 | 1022; // brk #0, or b to the next page
}
const BRK = BigInt(CODE + 4096 * (N - 1) + 8);

// x1 and x2 of a run of the chain on a fresh engine of core with opts, and the engine's counters.
function chain(core: Core, opts: EngineOptions = {}): { regs: string; stats: JitStats } {
  using e = core.newEngine(opts);
  e.map(CODE, 4096 * N, { read: true, write: true, execute: true });
  e.write(CODE, new Uint8Array(program.buffer));
  using cpu = e.newCpu();
  cpu.state.pc = BigInt(CODE);
  const ev = cpu.run();
  expect(ev.kind === 'fault' && ev.addr === BRK, 'the chain ends at its brk').toBe(true);
  return { regs: `${cpu.state.x(1)},${cpu.state.x(2)}`, stats: e.jitStats() };
}
async function recorded(jitModule: WebAssembly.Module, opts: EngineOptions = {}): Promise<AotPage[]> {
  const pages: AotPage[] = [];
  chain(await loadCore({ module: jitModule }), { ...opts, jit: { threshold: 0 }, aotRecord: (p) => void pages.push(p) });
  expect(pages.length, 'every page was recorded').toBe(N);
  return pages;
}
const compile = (b: Uint8Array[]): WebAssembly.Module[] => b.map((m) => new WebAssembly.Module(m as Uint8Array<ArrayBuffer>));
const want = async (aotModule: WebAssembly.Module): Promise<string> => chain(await loadCore({ module: aotModule })).regs;
// The run of the chain on the core with the installer alone, the modules installed: as the interpreter's, every page from its module.
async function runsAll(aotModule: WebAssembly.Module, modules: WebAssembly.Module[]): Promise<void> {
  const r = chain(await loadCore({ module: aotModule }), { aot: modules });
  expect(r.regs).toBe(await want(aotModule));
  expect(r.stats.aotMismatches, 'no page was refused for its words').toBe(0);
  expect(r.stats.aotMatches, 'every page ran from its module').toBe(N);
}

// The slots of the core's range (armu_jit_slots) that hold a function: none once every engine of the core is freed.
function held(core: Core): number {
  const c = core as unknown as { x: { __indirect_function_table: WebAssembly.Table }; slots: { first: number; count: number }; wide: boolean };
  const t = c.x.__indirect_function_table;
  let n = 0;
  for (let k = c.slots.first; k < c.slots.first + c.slots.count; k++) if (t.get((c.wide ? BigInt(k) : k) as number) !== null) n++;
  return n;
}
const byKey = (a: AotPage, b: AotPage): number => (a.key < b.key ? -1 : a.key > b.key ? 1 : 0);

describe('packAot', () => {
  test('gives the same bytes in whatever order the pages were recorded, with one page per key', async ({ module: jitModule, aotModule }) => {
    const pages = [...(await recorded(jitModule)), ...(await recorded(jitModule))];
    const shuffled = pages.map((p, i) => [(i * 7919) % 101, p] as const).sort((a, b) => a[0] - b[0]).map(([, p]) => p);
    for (const bound of [{}, { maxPages: 5 }]) {
      const one = packAot(pages, bound);
      expect(packAot(pages.slice().reverse(), bound), 'reversed').toEqual(one);
      expect(packAot(shuffled, bound), 'shuffled').toEqual(one);
    }
    const [bundle] = packAot(pages);
    const index = readAot(new WebAssembly.Module(bundle as Uint8Array<ArrayBuffer>));
    expect(index.pages.map((p) => p.key), 'one record per key, in increasing order').toEqual([...new Set(pages.map((p) => p.key))].sort());
    expect(index.pages.map((p) => p.fn)).toEqual([...Array(N).keys()]);
    expect(index.header).toEqual(pages[0].header);
    await runsAll(aotModule, compile([bundle]));
  });

  test('installs bundles that share a page, as the first of them records it', async ({ module: jitModule, aotModule }) => {
    const pages = await recorded(jitModule);
    const bundles = [packAot(pages.slice(0, 8))[0], packAot(pages.slice(4))[0]];
    await runsAll(aotModule, compile(bundles));
    await runsAll(aotModule, compile(bundles).reverse());
  });

  test('runs a key that two bundles hold from the first of them', async ({ module: jitModule, aotModule }) => {
    const pages = (await recorded(jitModule)).sort(byKey);
    // The second bundle's record of the shared key has other words: a page that ran from that record would be refused (aotMismatches).
    const second = packAot(pages.slice(5));
    aotSection(second[0]).setUint8(40 + 24, aotSection(second[0]).getUint8(40 + 24) ^ 1);
    const bundles = compile([packAot(pages.slice(0, 6))[0], second[0]]);
    await runsAll(aotModule, bundles);
    const r = chain(await loadCore({ module: aotModule }), { aot: bundles.slice().reverse() });
    expect(r.stats.aotMismatches, 'the other order runs the page from the altered record').toBe(1);
  });

  test('a page of an earlier bundle that is the last function of a later one leaves no slot filled past the later one\'s', async ({ module: jitModule, aotModule }) => {
    const pages = (await recorded(jitModule)).sort(byKey);
    const bundles = compile([packAot([...pages.slice(0, 6), pages[N - 1]])[0], packAot(pages.slice(6))[0]]);
    const core = await loadCore({ module: aotModule });
    const r = chain(core, { aot: bundles });
    expect(r.regs).toBe(await want(aotModule));
    expect(r.stats.aotMatches, 'every page ran from a module').toBe(N);
    expect(held(core), 'every slot went with the engine').toBe(0);
  });

  test('a bundle whose element segment is longer than its index is refused and fills no slot', async ({ module: jitModule, aotModule }) => {
    const [bundle] = packAot(await recorded(jitModule));
    const v = aotSection(bundle), n = 3;
    const index = new Uint8Array(v.buffer, v.byteOffset, 40 + n * 4120).slice();
    new DataView(index.buffer).setUint32(4, n, true);
    const core = await loadCore({ module: aotModule });
    const r = chain(core, { aot: compile([withIndex(withoutIndex(bundle), index)]) });
    expect(r.regs).toBe(await want(aotModule));
    expect(r.stats.aotLoads, 'the module was not instantiated').toBe(0);
    expect(r.stats.pagesRefused, 'its load was refused').toBeGreaterThan(0);
    expect(held(core), 'no slot was filled').toBe(0);
  });

  test('clearing a trial entry below the first slot refuses the bundle before live instantiation', async ({ module: jitModule, aotModule }) => {
    const modules = compile(packAot(await recorded(jitModule)));
    const core = await loadCore({ module: aotModule });
    const { x, wide } = core as unknown as { x: { __indirect_function_table: WebAssembly.Table }; wide: boolean };
    const clear = new WebAssembly.Module(new Uint8Array([
      0, 97, 115, 109, 1, 0, 0, 0,
      2, 16, 2, 1, 109, 1, 116, 1, 0x70, wide ? 4 : 0, 0, // import m.t: table
      1, 109, 1, 105, 3, wide ? 0x7e : 0x7f, 0, // import m.i: immutable index
      9, 9, 1, 4, 0x23, 0, 0x0b, 1, 0xd0, 0x70, 0x0b, // (elem (global.get 0) funcref (ref.null func))
    ]));
    const Instance = WebAssembly.Instance;
    let live = 0, trials = 0;
    using spy = vi.spyOn(WebAssembly, 'Instance').mockImplementation(class extends Instance {
      constructor(m: WebAssembly.Module, imports?: WebAssembly.Imports) {
        super(m, imports);
        const table = imports?.env?.tab as WebAssembly.Table;
        if (table === x.__indirect_function_table) live++;
        else {
          new Instance(clear, { m: { t: table, i: (wide ? 0n : 0) as number } });
          trials++;
        }
      }
    });
    chain(core, { aot: modules });
    expect(spy).toHaveBeenCalled();
    expect(trials).toBeGreaterThan(0);
    expect(live).toBe(0);
  });

  test('splits by a count of pages or of bytes, and every split runs', async ({ module: jitModule, aotModule }) => {
    const pages = await recorded(jitModule);
    const byPages = packAot(pages, { maxPages: 5 });
    expect(byPages.map((m) => readAot(new WebAssembly.Module(m as Uint8Array<ArrayBuffer>)).pages.length)).toEqual([5, 5, 2]);
    await runsAll(aotModule, compile(byPages));
    const whole = packAot(pages)[0].length, maxBytes = Math.ceil(whole / 3);
    const byBytes = packAot(pages, { maxBytes });
    expect(byBytes.length, 'more modules than the whole needs at that bound').toBeGreaterThanOrEqual(3);
    for (const m of byBytes) expect(m.length).toBeLessThanOrEqual(maxBytes);
    // In the other order too: each module's index is its own.
    await runsAll(aotModule, compile(byBytes).reverse());
    expect(() => packAot(pages, { maxBytes: 1000 }), 'a page alone over the bound').toThrow(RangeError);
    expect(packAot([]), 'no page, no module').toEqual([]);
  });
});

describe('a module that is not a bundle of this build is refused by name', () => {
  // The bundle with its section edited by f, compiled.
  const edited = (bundle: Uint8Array, f: (v: DataView) => void): WebAssembly.Module => {
    const c = bundle.slice();
    f(aotSection(c));
    return new WebAssembly.Module(c);
  };
  const refusal = async (aotModule: WebAssembly.Module, modules: WebAssembly.Module[], why: RegExp, opts: EngineOptions = {}): Promise<void> => {
    const core = await loadCore({ module: aotModule });
    expect(() => core.newEngine({ ...opts, aot: modules })).toThrow(expect.objectContaining({ code: 'ERR_ARMUSER_MODULE', message: expect.stringMatching(why) }));
  };
  test.for([
    ['format', (v: DataView) => v.setUint32(0, 2, true), /aot module 1 has the format 2/],
    ['version', (v: DataView) => v.setBigUint64(16, v.getBigUint64(16, true) + 1n, true), /aot module 1 was made for another build: its version is/],
    ['features', (v: DataView) => v.setBigUint64(24, v.getBigUint64(24, true) ^ 1n, true), /its features is/],
    ['layout', (v: DataView) => v.setBigUint64(32, v.getBigUint64(32, true) ^ 1n, true), /its layout is/],
    ['damaged', (v: DataView) => v.setUint32(4, 99, true), /a damaged section/],
    ['two records of one function', (v: DataView) => v.setUint32(40 + 4120 + 16, 0, true), /a damaged section/],
  ] as const)('%s', async ([, f, why], { module: jitModule, aotModule }) => {
    const [a, b] = packAot(await recorded(jitModule), { maxPages: 6 });
    await refusal(aotModule, [new WebAssembly.Module(a as Uint8Array<ArrayBuffer>), edited(b, f)], why);
  });
  test('without the section', async ({ aotModule }) => {
    await refusal(aotModule, [new WebAssembly.Module(new Uint8Array([0, 0x61, 0x73, 0x6d, 1, 0, 0, 0]))], /aot module 0 has no custom section armuser.aot/);
  });
  test('recorded by an engine of other features', async ({ module: jitModule, aotModule }) => {
    const jit = await loadCore({ module: jitModule });
    const base = await recorded(jitModule, { features: jit.baseFeatures });
    await refusal(aotModule, compile(packAot(base)), /its features is/);
    const all = await recorded(jitModule);
    await refusal(aotModule, compile(packAot(all)), /its features is/, { features: jit.baseFeatures });
    // The same features install.
    const r = chain(await loadCore({ module: aotModule }), { features: jit.baseFeatures, aot: compile(packAot(base)) });
    expect(r.stats.aotMatches).toBe(N);
  });
});

describe('a host that cannot compile bytes', () => {
  // WebAssembly.Module and WebAssembly.compile refuse bytes while f runs, as in a worker that imports its modules statically; a module compiled before
  // is still one (instanceof, customSections).
  const withoutCompile = <T>(f: () => T): T => {
    const { Module, compile } = WebAssembly;
    const refuse = (): never => {
      throw new WebAssembly.CompileError('this host compiles no bytes');
    };
    Object.assign(WebAssembly, { Module: new Proxy(Module, { construct: refuse }), compile: refuse });
    try {
      return f();
    } finally {
      Object.assign(WebAssembly, { Module, compile });
    }
  };
  test('runs from compiled modules alone', async ({ module: jitModule, aotModule }) => {
    const modules = compile(packAot(await recorded(jitModule), { maxPages: 4 }));
    const expected = await want(aotModule);
    const core = await loadCore({ module: aotModule });
    expect(() => withoutCompile(() => new WebAssembly.Module(new Uint8Array(8))), 'the host refuses bytes').toThrow(WebAssembly.CompileError);
    const r = withoutCompile(() => chain(core, { aot: modules }));
    expect(r.regs).toBe(expected);
    expect(r.stats.aotMatches).toBe(N);
    expect(r.stats.aotLoads, 'each module instantiated at the first use of one of its pages').toBe(3);
  });
});

// A page whose decoded words are older than its bytes: the guest calls page B once, which decodes it, stores a new first word into B in the direct
// region without the cache maintenance (no decoded code goes), and calls B until it is compiled, from the old decoded word. Code compiled so must
// not be recorded under the key of the new words: a later run whose B holds the new word from the start would run the old instruction.
describe('a page decoded before a store to it', () => {
  const A = 0x10000, B = 0x11000, CALLS = 64;
  const ADD = (imm: number): number => (0x91000021 | (imm << 10)) >>> 0; // add x1, x1, #imm
  const movz = (x: boolean, d: number, imm: number, hw = 0): number => ((x ? 0xd2800000 : 0x52800000) | (hw << 21) | (imm << 5) | d) >>> 0;
  const movk = (x: boolean, d: number, imm: number, hw = 0): number => ((x ? 0xf2800000 : 0x72800000) | (hw << 21) | (imm << 5) | d) >>> 0;
  const bl = (from: number, to: number): number => (0x94000000 | (((to - from) >> 2) & 0x3ffffff)) >>> 0;
  const bne = (off: number): number => (0x54000001 | (((off >> 2) & 0x7ffff) << 5)) >>> 0;
  const SUBS = 0xf10004a5, STR = 0xb90000e6, RET = 0xd65f03c0, BRK = 0xd4200000; // subs x5, x5, #1; str w6, [x7]
  const NEW = ADD(100);
  const a = [movz(true, 5, 1), movz(true, 7, B & 0xffff), movk(true, 7, B >>> 16, 1), movz(false, 6, NEW & 0xffff), movk(false, 6, NEW >>> 16, 1)];
  const loop = (): void => {
    const top = A + 4 * a.length;
    a.push(bl(top, B), SUBS, bne(top - (A + 4 * (a.length + 2))));
  };
  loop();
  a.push(STR, movz(true, 5, CALLS));
  loop();
  a.push(BRK);
  // x1 after a run of the program on a fresh engine of core with opts, B's first word `first` at the start, and the engine's counters.
  const run = (core: Core, first: number, opts: EngineOptions = {}): { x1: bigint; stats: JitStats } => {
    using e = core.newEngine(opts);
    e.mapDirect(A, 0x2000, { read: true, write: true, execute: true });
    e.write(A, new Uint8Array(new Uint32Array(a).buffer));
    e.write(B, new Uint8Array(new Uint32Array([first, RET]).buffer));
    using cpu = e.newCpu();
    cpu.state.pc = BigInt(A);
    const ev = cpu.run();
    expect(ev.kind === 'fault' && ev.addr === BigInt(A + 4 * (a.length - 1)), 'the program ends at its brk').toBe(true);
    return { x1: cpu.state.x(1), stats: e.jitStats() };
  };
  test('is not recorded under the key of its bytes', async ({ module: jitModule, aotModule }) => {
    const pages: AotPage[] = [];
    const rec = run(await loadCore({ module: jitModule }), ADD(1), { jit: { threshold: 4 }, aotRecord: (p) => void pages.push(p) });
    expect(rec.x1, 'the old decoded word ran until the end').toBe(1n + BigInt(CALLS));
    expect(rec.stats.pagesCompiled, 'both pages were compiled').toBeGreaterThanOrEqual(2);
    const aot = await loadCore({ module: aotModule });
    const want = run(aot, NEW).x1;
    const got = run(aot, NEW, { aot: compile(packAot(pages)) });
    expect(got.stats.aotMatches, 'the code of A ran from its module').toBeGreaterThan(0);
    expect(got.x1).toBe(want);
  });
});

// aotRecord is called inside a run: an exception it throws must not unwind the run, which would keep the cpu running and the engine busy for good.
test('an aotRecord that throws leaves the run whole and reports each error', async ({ module: jitModule, aotModule }) => {
  const reported: unknown[] = [], boom = new Error('aotRecord failed');
  const report = console.error;
  let calls = 0, regs = '';
  console.error = (_, error) => { reported.push(error); };
  try {
    using e = (await loadCore({ module: jitModule })).newEngine({ jit: { threshold: 0 }, aotRecord: () => {
      calls++;
      throw boom;
    } });
    e.map(CODE, 4096 * N, { read: true, write: true, execute: true });
    e.write(CODE, new Uint8Array(program.buffer));
    using cpu = e.newCpu();
    cpu.state.pc = BigInt(CODE);
    const ev = cpu.run();
    expect(ev.kind === 'fault' && ev.addr === BRK, 'the chain ends at its brk').toBe(true);
    regs = `${cpu.state.x(1)},${cpu.state.x(2)}`;
    expect(e.jitStats().pagesCompiled).toBe(N);
    // No cpu runs: the calls that need that succeed.
    e.jitDisable();
    e.aotClear();
  } finally {
    console.error = report;
  }
  expect(regs).toBe(await want(aotModule));
  expect(calls).toBe(N);
  expect(reported).toEqual(Array(N).fill(boom));
});
