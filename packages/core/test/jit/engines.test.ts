// @module-tag standard-jit
// The state of compiled code is the engine's own (include/armuser/jit.h): engines of one module instance with different settings, the calls
// that forget compiled code (armu_jit_disable, armu_aot_clear, armu_jit_after_restore) and their refusal while a cpu runs, the release of a
// page's slot when the page is freed, and max_code_bytes. The slots are the instance's, in the range of the function table the loader reserved
// (armu_jit_slots): code lies in it alone, a full range leaves pages interpreted, no range refuses compiled code, and a restore takes the range
// of the restored instance. The program is a loop whose every iteration goes from one page to the other and back,
// so that compiled code links the two pages; every run ends as the interpreter's.
import { describe, expect, vi } from 'vitest';
import { loadCore, type AotPage, type Core, type Engine, type EngineOptions, type JitStats } from '@armuser/core';
import { checkJitConfig } from '../../../../tests/support/jit.ts';
import { install } from '../../../../tests/support/aot.ts';
import { coreTest as test } from '../fixtures.ts';
import { checkJitLoader } from '../../../../tests/support/jit_loader.ts';

const CODE = 0x10000, P1 = 0x11000, ROUNDS = 5000;
const RWX = { read: true, write: true, execute: true };
// P0: subs x21, x21, #1; b.eq end; b P1; end: brk #0. P1: add x12, x12, #1; b P0.
const PAGE0 = new Uint8Array(new Uint32Array([0xf10006b5, 0x54000040, 0x140003fe, 0xd4200000]).buffer);
const PAGE1 = new Uint8Array(new Uint32Array([0x9100058c, 0x17fffbff]).buffer);

// What the tests reach below the package's API: the exports of the module, and the addresses of an engine and a cpu.
type Raw = { x: Record<string, (...a: unknown[]) => unknown> & { __indirect_function_table: WebAssembly.Table }; memory: WebAssembly.Memory; wide: boolean; malloc(n: number): number; release(ptr: number): void; big(n: number): number | bigint };
const raw = (core: Core): Raw => core as unknown as Raw;
const ptr = (o: Engine | object): number | bigint => (o as { ptr: number | bigint }).ptr;
const call = (core: Core, name: string, ...a: unknown[]): number => raw(core).x[name](...a) as number;

function dispatcher(core: Core, f: (st: number | bigint, ctx: number | bigint, word: number) => number): CallableFunction {
  const pointer = raw(core).wide ? 0x7e : 0x7f;
  const wrapper = new WebAssembly.Module(new Uint8Array([
    0, 97, 115, 109, 1, 0, 0, 0, 1, 8, 1, 0x60, 3, pointer, pointer, 0x7f, 1, 0x7f,
    2, 7, 1, 1, 109, 1, 102, 0, 0, 7, 5, 1, 1, 102, 0, 0,
  ]));
  return new WebAssembly.Instance(wrapper, { m: { f } }).exports.f as CallableFunction;
}

function pageHeat(core: Core, ctx: number | bigint): number {
  const view = new DataView(raw(core).memory.buffer);
  const at = Number(ctx) + (raw(core).wide ? 128 : 92);
  const page = raw(core).wide ? Number(view.getBigUint64(at, true)) : view.getUint32(at, true);
  return page + view.getUint32(at + (raw(core).wide ? 8 : 4), true) + 4;
}

function load(e: Engine): void {
  e.map(CODE, 0x2000, RWX);
  e.write(CODE, PAGE0);
  e.write(P1, PAGE1);
}
// A run of the loop on a cpu of e from the start: x12 at the end, which is ROUNDS - 1.
function loop(e: Engine): bigint {
  using cpu = e.newCpu();
  cpu.state.setX(21, BigInt(ROUNDS));
  cpu.state.pc = BigInt(CODE);
  const ev = cpu.run();
  expect(ev).toEqual({ kind: 'fault', fault: 'brk', protection: false, addr: BigInt(CODE + 12), size: 0, insn: 0xd4200000 });
  return cpu.state.x(12);
}
const WANT = BigInt(ROUNDS - 1);

test.for(['compile', 'instance', 'install', 'table', 'memory'])('a failed %s leaves a runnable cpu and reusable slots', async (fault, { module }) => {
  const fail = (): never => { throw new RangeError(fault); };
  const grow = fault === 'table' ? vi.spyOn(WebAssembly.Table.prototype, 'grow').mockImplementation(fail) : null;
  try {
    const core = await loadCore({ module, jitSlots: 2 });
    using e = core.newEngine();
    load(e);
    using cpu = e.newCpu();
    const run = (): void => {
      cpu.state.setX(12, 0n);
      cpu.state.setX(21, BigInt(ROUNDS));
      cpu.state.pc = BigInt(CODE);
      expect(cpu.run().kind).toBe('fault');
      expect(cpu.state.x(12)).toBe(WANT);
    };
    run();
    e.jitEnable({ threshold: 0 });
    const hook = fault === 'compile' ? vi.spyOn(WebAssembly, 'Module').mockImplementation(fail)
      : fault === 'instance' ? vi.spyOn(WebAssembly, 'Instance').mockImplementation(fail)
      : fault === 'install' ? vi.spyOn(raw(core).x.__indirect_function_table, 'set').mockImplementation(fail)
      : fault === 'memory' ? vi.spyOn(raw(core).memory, 'grow').mockImplementation(fail) : grow!;
    try {
      run();
      expect(e.jitStats()).toMatchObject({ loadFailures: 2, lastFailure: ['compile', 'instance', 'install', 'table', 'memory'].indexOf(fault) + 2, codeBytes: 0, livePages: 0, insns: 0 });
      run();
      expect(e.jitStats().loadFailures).toBe(2);
      expect(e.jitStats().failureSerial).toBeGreaterThan(0);
      expect(e.jitStats().workerKeyFailures).toBe(0);
    } finally {
      hook.mockRestore();
    }
    e.jitDisable();
    e.jitEnable({ threshold: 0 });
    run();
    expect(e.jitStats().livePages).toBe(2);
    e.jitDisable();
  } finally {
    grow?.mockRestore();
  }
});

test('a recording callback cannot wait for the run that called it', ({ core }) => {
  const results: number[][] = [];
  const direct = 0x20000;
  using other = core.newEngine();
  other.map(CODE, 4096, RWX);
  using e: Engine = core.newEngine({ jit: { threshold: 0 }, aotRecord: () => {
    results.push([
      call(core, 'armu_mem_protect', ptr(e), BigInt(CODE), 4096n, 1),
      call(core, 'armu_mem_region_set_exec', ptr(e), BigInt(direct), 4096n, 0),
      call(core, 'armu_mem_unmap', ptr(e), BigInt(P1), 4096n),
      call(core, 'armu_mem_map', ptr(e), BigInt(CODE), 4096n, 7, raw(core).big(0)),
      call(core, 'armu_mem_map', ptr(e), BigInt(0x30000 + results.length * 4096), 4096n, 1, raw(core).big(0)),
      call(core, 'armu_mem_protect', ptr(other), BigInt(CODE), 4096n, 1),
    ]);
  } });
  e.mapDirect(direct, 4096, { read: true });
  e.regionSetExec(direct, 4096, true);
  load(e);
  expect(loop(e)).toBe(WANT);
  const expected = [-4100, -4100, -4100, -4100, 0, 0];
  expect(results).toEqual([expected, expected]);
  e.regionSetExec(direct, 4096, false);
  e.protect(CODE, 4096, { read: true });
});

test('loader count, reservation and missing-export rollback', async ({ module }) => {
  using instantiate = vi.spyOn(WebAssembly, 'instantiate');
  const c = raw(await loadCore({ module, jitSlots: 65 }));
  const table = c.x.__indirect_function_table, at = c.malloc(512);
  try {
    const first = Number(table.length) - 65 + 1;
    table.grow(c.big(1) as number);
    c.x.armu_jit_forget_slots();
    expect(c.x.armu_jit_slots(first, 65)).toBe(0);
    checkJitLoader(instantiate.mock.calls[0][1]!.env, table, first, 65, c.memory, c.big(at));
  } finally {
    c.release(at);
  }
});

test('a module without the private bounds export can move its reservation inside Wasm', async ({ moduleBytes }) => {
  const bytes = Buffer.from(moduleBytes);
  const at = bytes.indexOf('armu_private_jit_bound');
  expect(at).toBeGreaterThan(0);
  bytes[at] = 120;
  using instantiate = vi.spyOn(WebAssembly, 'instantiate');
  const core = await loadCore({ module: bytes, jitSlots: 2 });
  const x = (await instantiate.mock.results[0].value as WebAssembly.Instance).exports;
  const t = x.__indirect_function_table as WebAssembly.Table;
  const first = Number(t.grow(raw(core).big(2) as number));
  (x.armu_jit_forget_slots as CallableFunction)();
  expect((x.armu_jit_slots as CallableFunction)(first, 2)).toBe(0);
  using e = core.newEngine({ jit: { threshold: 0 } });
  load(e);
  expect(loop(e)).toBe(WANT);
  expect(e.jitStats().pagesCompiled).toBe(2);
  const index = (slot: number): number => raw(core).big(slot) as number;
  const neighbor = x.armu_jit_slots;
  t.set(index(first - 1), neighbor);
  const page = t.get(index(first));
  expect(typeof page).toBe('function');
  (instantiate.mock.calls[0][1]!.env.armu_jit_release as CallableFunction)(ptr(e), first - 1, 2);
  expect(t.get(index(first - 1))).toBe(neighbor);
  expect(t.get(index(first))).toBe(page);
});

describe('engines of one instance', () => {
  test('keep their own settings and counters', ({ core }) => {
    using a = core.newEngine({ jit: { threshold: 0 } });
    load(a);
    using b = core.newEngine({});
    load(b);
    using c = core.newEngine({ jit: { threshold: 0, maxCodeBytes: 1 } });
    load(c);
    for (const e of [a, b, c, a, b, c]) expect(loop(e)).toBe(WANT);
    const [sa, sb, sc] = [a, b, c].map((e) => e.jitStats());
    expect(sa.pagesCompiled, 'the compiling engine compiled both pages').toBe(2);
    expect(sa.links, 'its code links the pages').toBeGreaterThan(0);
    expect(sb.pagesCompiled + sb.entries + sb.aotLookups, 'the interpreting engine has no compiled code').toBe(0);
    expect(sc.pagesCompiled, 'the engine with a limit of one byte compiled nothing').toBe(0);
    expect(sc.pagesOverBudget).toBeGreaterThan(0);
  });

  test('install their own modules', ({ core }) => {
    const pages: AotPage[] = [];
    {
      using r = core.newEngine({ jit: { threshold: 0 }, aotRecord: (p) => pages.push(p) });
      load(r);
      expect(loop(r)).toBe(WANT);
    }
    expect(pages.length).toBe(2);
    const aot = install(pages);
    // b compiles, so it would run any installed code it found for its pages.
    using a = core.newEngine({ aot });
    load(a);
    using b = core.newEngine({ jit: { threshold: 0 } });
    load(b);
    expect(loop(a)).toBe(WANT);
    expect(loop(b)).toBe(WANT);
    expect(a.jitStats().aotMatches, 'the installing engine ran its modules').toBe(2);
    const sb = b.jitStats();
    expect(sb.aotLookups + sb.aotMatches, 'the other engine found nothing installed').toBe(0);
    expect(sb.pagesCompiled, 'it compiled its pages').toBe(2);
  });
});

test('retiring one grouped page leaves the module charged until its last slot goes', ({ core }) => {
  using e = core.newEngine({ jit: { threshold: 0, groupPages: true } });
  load(e);
  expect(loop(e)).toBe(WANT);
  const both = e.jitStats();
  expect(both.pagesCompiled).toBe(3);
  expect(both.livePages).toBe(2);
  expect(both.links).toBeGreaterThan(0);
  e.unmap(P1, 4096);
  expect(e.jitStats().livePages).toBe(1);
  expect(e.jitStats().codeBytes).toBe(both.codeBytes);
  e.map(P1, 4096, RWX);
  e.write(P1, new Uint8Array(new Uint32Array([0x9100098c, 0x17fffbff]).buffer));
  expect(loop(e)).toBe(2n * WANT);
  e.jitDisable();
  expect(e.jitStats().codeBytes).toBe(0);
  expect(e.jitStats().pagesReleased).toBe(e.jitStats().pagesCompiled);
});

test.for([
  ['guest store', 0xb9000062, 2n], // str w2, [x3]
  ['instruction-cache invalidation', 0xd50b7523, 1n], // ic ivau, x3
] as const)('%s retires only its target in a page group', ([, instruction, increment], { core }) => {
  using e = core.newEngine({ jit: { threshold: 0, groupPages: true } });
  load(e);
  using cpu = e.newCpu();
  expect(loop(e)).toBe(WANT);
  const both = e.jitStats();
  const pc = CODE + 0x40000;
  e.map(pc, 4096, RWX);
  e.write(pc, new Uint8Array(new Uint32Array([instruction]).buffer));
  cpu.state.pc = BigInt(pc);
  cpu.state.setX(2, 0x9100098cn);
  cpu.state.setX(3, BigInt(P1));
  expect(cpu.run({ exact: true, budget: 1 }).kind).toBe('yield');
  expect(e.jitStats().livePages).toBe(1);
  expect(e.jitStats().codeBytes).toBe(both.codeBytes);
  cpu.state.pc = BigInt(CODE);
  cpu.state.setX(21, 1n);
  expect(cpu.run().kind).toBe('fault');
  expect(e.jitStats().pagesCompiled).toBe(both.pagesCompiled);
  expect(e.jitStats().entries).toBeGreaterThan(both.entries);
  expect(loop(e)).toBe(increment * WANT);
});

test('only hot pages in the same aligned 64-page range join a promotion', ({ core }) => {
  using e = core.newEngine({ jit: { threshold: 2, groupPages: true } });
  using cpu = e.newCpu();
  const run = (pc: number): void => {
    cpu.state.pc = BigInt(pc);
    expect(cpu.run().kind).toBe('fault');
  };
  e.map(0x3f000, 0x3000, RWX);
  for (const pc of [0x3f000, 0x40000, 0x41000]) e.write(pc, new Uint8Array(new Uint32Array([0xd4200000]).buffer));
  run(0x41000);
  for (const pc of [0x3f000, 0x40000]) for (let i = 0; i < 3; i++) run(pc);
  expect(e.jitStats().pagesCompiled).toBe(2);
  expect(e.jitStats().livePages).toBe(2);
  run(0x41000);
  run(0x41000);
  expect(e.jitStats().pagesCompiled).toBe(4);
  expect(e.jitStats().livePages).toBe(3);
});

function fillRange(e: Engine, pages = 64, rewrites = 0, dense = false): number[] {
  using cpu = e.newCpu();
  const counts = [];
  e.map(0x40000, pages * 4096, RWX);
  const words = new Uint32Array(dense ? 1024 : 1);
  // Alternate x12 and x13 so adjacent writes cannot shrink the oversized group.
  for (let i = 0; i < words.length - 1; i++) words[i] = i % 2 ? 0x910009ad : 0x9100098c;
  words[words.length - 1] = 0xd4200000;
  let total = 0;
  for (let i = 0; i < pages + rewrites; i++) {
    const pc = 0x40000 + Math.min(i, pages - 1) * 4096;
    e.write(pc, new Uint8Array(words.buffer));
    cpu.state.pc = BigInt(pc);
    expect(cpu.run().kind).toBe('fault');
    const { pagesCompiled: compiled, codeBytes } = e.jitStats();
    if (compiled - total > 1 && compiled - total === i + 1) expect(codeBytes).toBeLessThanOrEqual(256 * 1024);
    counts.push(compiled - total);
    total = compiled;
  }
  expect(e.jitStats().livePages).toBe(pages);
  return counts;
}

test('filling a 64-page range compiles at most three bodies per hot page', ({ core }) => {
  using e = core.newEngine({ jit: { threshold: 0, groupPages: true } });
  const counts = fillRange(e);
  expect(counts[1]).toBe(2);
  expect(counts.reduce((sum, count) => sum + count, 0)).toBeLessThanOrEqual(3 * 64);
});

test('a sparse range reaches a full module within the work bound', ({ core }) => {
  using e = core.newEngine({ jit: { threshold: 0, groupPages: true } });
  expect(fillRange(e).at(-1)).toBe(64);
});

test('repeatedly replacing one page leaves its grouped siblings alone', async ({ core, module }) => {
  using e = core.newEngine({ jit: { threshold: 0, groupPages: true } });
  expect(fillRange(e, 16, 4).slice(16)).toEqual([1, 1, 1, 1]);
  using replacement = (await loadCore({ module })).newEngine({ jit: { threshold: 0, groupPages: true } });
  const counts = fillRange(replacement, 2, 100);
  expect(counts).toEqual([1, 2, ...Array(100).fill(1)]);
});

test('forgetting compiled code also forgets its grouping attempts', ({ core }) => {
  using e = core.newEngine({ jit: { threshold: 0, groupPages: true } });
  load(e);
  using cpu = e.newCpu();
  expect(loop(e)).toBe(WANT);
  e.jitEnable({ threshold: 0, groupPages: true });
  expect(call(core, 'armu_jit_record', ptr(e), 1)).toBe(0);
  cpu.state.pc = BigInt(CODE);
  cpu.state.setX(21, 1n);
  expect(cpu.run().kind).toBe('fault');
  expect(call(core, 'armu_jit_record', ptr(e), 0)).toBe(0);
  expect(loop(e)).toBe(WANT);
  expect(e.jitStats().pagesCompiled).toBe(6);
});

test('repeated refusals back off across group and single loads', ({ core, onTestFinished }) => {
  using e = core.newEngine({ jit: { threshold: 0, groupPages: true } }), cpu = e.newCpu();
  const table = raw(core).x.__indirect_function_table, set = table.set.bind(table);
  onTestFinished(() => { table.set = set; });
  let refusals = 0;
  e.map(0x40000, 16 * 4096, RWX);
  for (let i = 0; i < 16; i++) {
    if (i === 3) table.set = (slot, f) => {
      if (f) {
        refusals++;
        throw new Error('refuse installation');
      }
      set(slot, f);
    };
    cpu.state.pc = BigInt(0x40000 + i * 4096);
    expect(cpu.run().kind).toBe('fault');
  }
  expect(e.jitStats().livePages).toBe(3);
  expect(refusals).toBe(5);
  expect(e.jitStats().loadFailures).toBe(refusals);
});

test('dense pages fall back before installing an oversized group', ({ core }) => {
  using e = core.newEngine({ jit: { threshold: 0, groupPages: true } });
  const counts = fillRange(e, 16, 0, true);
  expect(counts[7]).toBe(8);
  expect(counts.at(-1)).toBe(1);
});

test('runtime pages grow to admit successive indirect destinations and recordings retain cold entries', ({ core }) => {
  const pages: AotPage[] = [];
  // br x0 followed by twelve independent add/brk pairs. Each add was a static entry in recorded pages.
  const words = new Uint32Array([0xd61f0000, ...Array.from({ length: 12 }, () => [0x91000421, 0xd4200000]).flat()]);
  for (const mode of ['record', 'runtime', 'installed']) {
    const opts: EngineOptions = mode === 'installed' ? { aot: install(pages) } : { jit: { threshold: 0 } };
    if (mode === 'record') opts.aotRecord = (p) => pages.push(p);
    using e = core.newEngine(opts);
    using cpu = e.newCpu();
    e.map(CODE, 4096, RWX);
    e.write(CODE, new Uint8Array(words.buffer));
    const run = (dest: bigint): void => {
      cpu.state.pc = BigInt(CODE);
      cpu.state.setX(0, dest);
      cpu.state.setX(1, 40n);
      expect(cpu.run()).toMatchObject({ kind: 'fault', fault: 'brk', addr: dest + 4n });
      expect(cpu.state.x(1)).toBe(41n);
    };
    const count = mode === 'record' ? 1 : 12;
    for (let i = 0; i < count; i++) {
      const dest = BigInt(CODE + 4 + 8 * i);
      const before = e.jitStats();
      run(dest);
      if (mode === 'runtime') {
        expect(e.jitStats().misses).toBe(before.misses + 1);
        const batch = Math.min((i + 1) * 256, 1024);
        for (let n = 1; n < batch - 1; n++) run(dest);
        expect(e.jitStats().pagesCompiled).toBe(i + 1);
        run(dest);
        const grown = e.jitStats();
        expect(grown.pagesCompiled).toBe(i + 2);
        run(dest);
        expect(e.jitStats().misses).toBe(grown.misses);
      } else {
        expect(e.jitStats().misses).toBe(0);
        if (mode === 'installed') expect(e.jitStats().aotMatches).toBe(1);
      }
    }
  }
});

test('a misaligned branch after a dispatch miss faults at the original PC', ({ core }) => {
  using e = core.newEngine({ jit: { threshold: 0 } });
  using cpu = e.newCpu();
  e.map(CODE, 4096, RWX);
  e.write(CODE, new Uint8Array(new Uint32Array([0xd61f0000, 0xd61f0020, 0xd4200000]).buffer));
  cpu.state.pc = BigInt(CODE);
  cpu.state.setX(0, BigInt(CODE + 4));
  cpu.state.setX(1, BigInt(CODE + 9));
  expect(cpu.run()).toMatchObject({ kind: 'fault', fault: 'fetch', addr: BigInt(CODE + 9) });
});

test('an indirect destination that loops to itself converges within one run', ({ core }) => {
  using e = core.newEngine({ jit: { threshold: 0 } });
  using cpu = e.newCpu();
  e.map(CODE, 4096, RWX);
  e.write(CODE, new Uint8Array(new Uint32Array([0xd61f0000, 0x14000000]).buffer));
  cpu.state.pc = BigInt(CODE);
  cpu.state.setX(0, BigInt(CODE + 4));
  expect(cpu.run({ budget: 10000 })).toMatchObject({ kind: 'yield', reason: 'budget' });
  expect(e.jitStats()).toMatchObject({ misses: 256, pagesCompiled: 2 });
  expect(e.jitStats().insns).toBeGreaterThan(9700);
});

test('installed static and explicitly recorded entries survive replacement and promotion', ({ core }) => {
  const pages: AotPage[] = [];
  const words = new Uint8Array(new Uint32Array([0xd503201f, 0xd503201f, 0xd503201f, 0xd4200000, 0xd4200000]).buffer);
  for (const recording of [true, false]) {
    using e = core.newEngine(recording ? { jit: { threshold: 0, groupPages: true }, aotRecord: (p) => pages.push(p) } : { jit: { threshold: 0, groupPages: true }, aot: install(pages) });
    using cpu = e.newCpu();
    e.map(CODE, 8192, RWX);
    e.write(CODE, words);
    e.write(P1, new Uint8Array(new Uint32Array([0xd4200000]).buffer));
    const run = (pc: number): void => {
      cpu.state.pc = BigInt(pc);
      expect(cpu.run()).toMatchObject({ kind: 'fault', fault: 'brk' });
    };
    if (recording) {
      run(CODE + 4);
      expect(call(core, 'armu_jit_record', ptr(e), 0)).toBe(0);
      run(P1);
      for (const word of [0, 1, 4]) run(CODE + 4 * word);
      expect(e.jitStats()).toMatchObject({ pagesCompiled: 3, misses: 0 });
    } else {
      for (let i = 0; i < 256; i++) run(CODE + 8);
      expect(e.jitStats()).toMatchObject({ aotMatches: 1, pagesCompiled: 1, misses: 256 });
      for (const promoted of [false, true]) {
        if (promoted) run(P1);
        for (const word of [0, 1, 2, 4]) run(CODE + 4 * word);
        expect(e.jitStats()).toMatchObject({ misses: 256, pagesCompiled: promoted ? 3 : 1 });
      }
    }
  }
});

test('a recording recompiles for an indirect destination after 16 misses', ({ core }) => {
  const pages: AotPage[] = [];
  using e = core.newEngine({ jit: { threshold: 0 }, aotRecord: (p) => pages.push(p) });
  using cpu = e.newCpu();
  e.map(CODE, 4096, RWX);
  // br x0; nop; add x1, x1, #1; brk: the add is no static entry.
  e.write(CODE, new Uint8Array(new Uint32Array([0xd61f0000, 0xd503201f, 0x91000421, 0xd4200000]).buffer));
  const run = (times: number): void => {
    for (let i = 0; i < times; i++) {
      cpu.state.pc = BigInt(CODE);
      cpu.state.setX(0, BigInt(CODE + 8));
      expect(cpu.run()).toMatchObject({ kind: 'fault', fault: 'brk' });
    }
  };
  run(15);
  expect(pages).toHaveLength(1);
  run(1);
  expect(pages).toHaveLength(2);
});

test('a dense suffix is charged only when requested', ({ core }) => {
  using e = core.newEngine({ jit: { threshold: 0, maxCodeBytes: 4096 } });
  using cpu = e.newCpu();
  const words = new Uint32Array(512).fill(0x91000421); // add x1, x1, #1
  words[0] = words[511] = 0xd4200000;
  e.map(CODE, 4096, RWX);
  e.write(CODE, new Uint8Array(words.buffer));
  for (let i = 0; i <= 256; i++) {
    cpu.state.pc = BigInt(i === 0 ? CODE : CODE + 4);
    expect(cpu.run()).toMatchObject({ kind: 'fault', fault: 'brk' });
  }
  expect(e.jitStats()).toMatchObject({ pagesCompiled: 1, pagesOverBudget: 1, livePages: 1, misses: 256 });
});

test.for(['slot', 'bytes'])('a refused extension retains the old entry and retries after freeing %s', async (resource, { module }) => {
  const core = await loadCore({ module, jitSlots: resource === 'slot' ? 2 : 8 });
  const words = new Uint8Array(new Uint32Array([0xd4200000, 0xd4200000, 0xd4200000]).buffer);
  let single: number;
  {
    using probe = core.newEngine({ jit: { threshold: 0 } });
    probe.map(CODE, 4096, RWX);
    probe.write(CODE, words);
    using p = probe.newCpu();
    p.state.pc = BigInt(CODE);
    p.run();
    single = probe.jitStats().codeBytes;
  }
  using e = core.newEngine({ jit: { threshold: 0, maxCodeBytes: resource === 'bytes' ? 2 * single : 0 } });
  using cpu = e.newCpu();
  e.map(CODE, 8192, RWX);
  for (const pc of [CODE, P1]) e.write(pc, words);
  const run = (pc: number): void => {
    cpu.state.pc = BigInt(pc);
    const ev = cpu.run();
    if (ev.kind !== 'fault' || ev.fault !== 'brk' || ev.addr !== BigInt(pc)) throw new Error('expected brk at entry');
  };
  run(CODE);
  run(P1);
  const refused = resource === 'slot' ? 'pagesNoSlot' : 'pagesOverBudget';
  for (let i = 0; i < 256; i++) run(CODE + 4);
  expect(e.jitStats()).toMatchObject({ [refused]: 1, pagesCompiled: 2 });
  run(CODE);
  expect(e.jitStats().misses).toBe(256);
  if (resource === 'bytes') {
    for (let i = 0; i < 65536; i++) run(CODE + 4);
    expect(e.jitStats().pagesOverBudget).toBe(1);
    for (let i = 0; i < 32767; i++) run(CODE + 8);
    expect(e.jitStats().pagesOverBudget).toBe(2);
  }
  e.unmap(P1, 4096);
  if (resource === 'slot') {
    for (let i = 0; i < 32766; i++) run(CODE + 4);
    expect(e.jitStats().pagesCompiled).toBe(2);
  }
  for (let i = 0; i < (resource === 'slot' ? 1 : 32767); i++) run(CODE + 4);
  const grown = e.jitStats();
  expect(grown.pagesCompiled).toBe(3);
  run(CODE);
  run(CODE + 4);
  expect(e.jitStats().misses).toBe(grown.misses);
});

test.for([false, true])('a miss recompiles only the page needing an entry (installed = %s)', (installed, { core }) => {
  const pages: AotPage[] = [];
  if (installed) {
    using recorder = core.newEngine({ jit: { threshold: 0 }, aotRecord: (p) => { if (p.base === BigInt(P1)) pages.push(p); } });
    load(recorder);
    expect(loop(recorder)).toBe(WANT);
    expect(pages).toHaveLength(1);
  }
  using e = core.newEngine({ jit: { threshold: 0, groupPages: true }, aot: installed ? install(pages) : undefined });
  load(e);
  using cpu = e.newCpu();
  expect(loop(e)).toBe(WANT);
  const before = e.jitStats();
  for (let i = 0; i < 260; i++) {
    cpu.state.pc = BigInt(P1 + 4);
    cpu.state.setX(21, 1n);
    expect(cpu.run().kind).toBe('fault');
  }
  const after = e.jitStats();
  expect(after.misses - before.misses).toBe(256);
  expect(after.pagesCompiled - before.pagesCompiled).toBe(1);
  expect(after.pagesReleased - before.pagesReleased).toBe(installed ? 0 : 1);
  e.jitDisable();
  expect(e.jitStats().codeBytes).toBe(0);
});

test('group promotion uses replacement credit and falls back when it cannot reserve adjacent slots', async ({ module }) => {
  let maxCodeBytes: number;
  {
    using measured = (await loadCore({ module })).newEngine({ jit: { threshold: 0, groupPages: true } });
    load(measured);
    expect(loop(measured)).toBe(WANT);
    maxCodeBytes = measured.jitStats().codeBytes;
  }
  for (const delta of [0, -1]) {
    using e = (await loadCore({ module })).newEngine({ jit: { threshold: 0, groupPages: true, maxCodeBytes: maxCodeBytes + delta } });
    load(e);
    expect(loop(e)).toBe(WANT);
    const stats = e.jitStats();
    expect(stats.codeBytes).toBeLessThanOrEqual(maxCodeBytes + delta);
    expect(stats.livePages).toBe(delta === 0 ? 2 : 1);
    expect(stats.pagesOverBudget).toBe(delta === 0 ? 0 : 1);
  }
  using e = (await loadCore({ module, jitSlots: 2 })).newEngine({ jit: { threshold: 0, groupPages: true } });
  load(e);
  expect(loop(e)).toBe(WANT);
  expect(e.jitStats().pagesCompiled).toBe(2);
  expect(e.jitStats().livePages).toBe(2);
});

test('a refusal after writing the middle of a group leaves every slot reusable', async ({ module, onTestFinished }) => {
  const core = await loadCore({ module, jitSlots: 8 });
  using e = core.newEngine({ jit: { threshold: 0, groupPages: true } }), cpu = e.newCpu();
  const { x, wide } = raw(core);
  const table = x.__indirect_function_table, first = Number(table.length) - 8;
  const set = table.set.bind(table);
  onTestFinished(() => { table.set = set; });
  let writes = 0, refusedSlot = -1;
  e.map(CODE, 4 * 4096, RWX);
  for (let i = 0; i < 4; i++) {
    if (i === 3) table.set = (k, f) => {
      if (Number(k) === refusedSlot) throw new Error('setter still refuses this slot');
      set(k, f);
      if (f && ++writes === 2) {
        refusedSlot = Number(k);
        throw new Error('refuse after storing f01');
      }
    };
    cpu.state.pc = BigInt(CODE + i * 4096);
    expect(cpu.run().kind).toBe('fault');
  }
  expect(writes).toBe(3);
  expect(e.jitStats().livePages).toBe(4);
  e.jitDisable();
  expect(entries(table, wide, first, first + 8)).toEqual(Array(8).fill(null));
});

test.for([false, true])('a load callback can run a second cpu (groupPages = %s)', async (groupPages, { module, onTestFinished }) => {
  const core = await loadCore({ module, jitSlots: 8 });
  let maxCodeBytes: number;
  {
    using measured = core.newEngine({ jit: { threshold: 0, groupPages } });
    load(measured);
    expect(loop(measured)).toBe(WANT);
    maxCodeBytes = measured.jitStats().codeBytes;
  }
  using e = core.newEngine({ jit: { threshold: 0, groupPages, maxCodeBytes } });
  load(e);
  const table = raw(core).x.__indirect_function_table;
  const set = table.set.bind(table);
  onTestFinished(() => { table.set = set; });
  let nested: bigint | undefined;
  table.set = (k, f) => {
    set(k, f);
    if (f && Number(k) === Number(table.length) - 7 && nested === undefined) {
      nested = 0n;
      nested = loop(e);
    }
  };
  expect(loop(e)).toBe(WANT);
  expect(nested).toBe(WANT);
  expect(e.jitStats().codeBytes).toBe(maxCodeBytes);
  e.jitDisable();
  expect(e.jitStats().livePages).toBe(0);
  expect(e.jitStats().codeBytes).toBe(0);
});

test('writing a member during installation keeps its replacement independent', async ({ module, onTestFinished }) => {
  const core = await loadCore({ module, jitSlots: 3 });
  using e = core.newEngine({ jit: { threshold: 0, groupPages: true } });
  load(e);
  using cpu = e.newCpu();
  const { x } = raw(core);
  const table = x.__indirect_function_table, set = table.set.bind(table);
  onTestFinished(() => { table.set = set; });
  let written = false;
  table.set = (k, f) => {
    set(k, f);
    if (written || !f || Number(k) !== Number(table.length) - 2) return;
    written = true;
    expect(call(core, 'armu_jit_after_restore', ptr(e))).toBe(-4100);
    e.write(CODE, new Uint8Array(new Uint32Array([0x9100098c, 0xd4200000]).buffer));
  };
  cpu.state.pc = BigInt(CODE);
  cpu.state.setX(21, 2n);
  expect(cpu.run().kind).toBe('fault');
  expect(written).toBe(true);
  expect(cpu.state.x(12)).toBe(3n);
  expect(cpu.state.pc).toBe(BigInt(CODE + 4));
  expect(e.jitStats().livePages).toBe(2);
  e.jitDisable();
  expect(e.jitStats().codeBytes).toBe(0);
});

test('a nested run during AOT load leaves every grouped JIT slot accounted for', async ({ module, onTestFinished }) => {
  const core = await loadCore({ module, jitSlots: 16 });
  const pages: AotPage[] = [];
  {
    using recorder = core.newEngine({ jit: { threshold: 0 }, aotRecord: (page) => pages.push(page) });
    load(recorder);
    expect(loop(recorder)).toBe(WANT);
  }
  using e = core.newEngine({ aot: install(pages), jit: { threshold: 0, groupPages: true } });
  load(e);
  const { x, wide } = raw(core);
  const table = x.__indirect_function_table, first = Number(table.length) - 16;
  const get = table.get.bind(table);
  onTestFinished(() => { table.get = get; });
  let nested: bigint | undefined;
  table.get = (k) => {
    if (nested === undefined) {
      nested = 0n;
      nested = loop(e);
    }
    return get(k);
  };
  expect(loop(e)).toBe(WANT);
  expect(nested).toBe(WANT);
  e.aotClear();
  expect(entries(table, wide, first, first + 16).every((f) => f === null)).toBe(true);
});

test('recording with grouping enabled preserves each byte of the v1 bundle', async ({ module }) => {
  const record = async (groupPages: boolean): Promise<AotPage[]> => {
    const pages: AotPage[] = [];
    using e = (await loadCore({ module })).newEngine({ jit: { threshold: 0, groupPages }, aotRecord: (p) => pages.push(p) });
    load(e);
    expect(loop(e)).toBe(WANT);
    return pages;
  };
  const single = await record(false);
  expect(single.length).toBe(2);
  expect(await record(true)).toEqual(single);
});

describe('forgetting compiled code', () => {
  test('enable, disable and enable again', ({ core }) => {
    using e = core.newEngine({ jit: { threshold: 0 } });
    load(e);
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
    e.jitEnable({ threshold: 0 });
    expect(loop(e)).toBe(WANT);
    const s3 = e.jitStats();
    expect(s3.pagesCompiled, 'the pages were compiled again').toBe(s1.pagesCompiled + 2);
    expect(s3.links).toBeGreaterThan(s1.links);
  });

  test('aot clear', ({ core }) => {
    const pages: AotPage[] = [];
    {
      using r = core.newEngine({ jit: { threshold: 0 }, aotRecord: (p) => pages.push(p) });
      load(r);
      loop(r);
    }
    using e = core.newEngine({ aot: install(pages) });
    load(e);
    expect(loop(e)).toBe(WANT);
    const s1 = e.jitStats();
    expect(s1.aotLoads).toBe(1);
    expect(s1.links).toBeGreaterThan(0);
    e.aotClear();
    expect(loop(e)).toBe(WANT);
    const s2 = e.jitStats();
    expect(s2.entries, 'no installed code ran after the clear').toBe(s1.entries);
    expect(s2.aotLookups, 'nothing was looked up').toBe(s1.aotLookups);
  });

  test('every call that forgets is refused while a cpu of the engine runs', ({ core }) => {
    const got: Record<string, string> = {};
    const code = (f: () => void): string => {
      try {
        f();
        return 'ok';
      } catch (error) {
        return (error as { code?: string }).code ?? 'other';
      }
    };
    // armu_jit_recorded is called from the run.
    using e: Engine = core.newEngine({
      jit: { threshold: 0 },
      aotRecord: () => {
        got.enable = code(() => e.jitEnable());
        got.disable = code(() => e.jitDisable());
        got.install = code(() => e.aotInstall([]));
        got.clear = code(() => e.aotClear());
        got.afterRestore = code(() => e.afterRestore());
      },
    });
    load(e);
    expect(loop(e)).toBe(WANT);
    const B = 'ERR_ARMUSER_BUSY';
    expect(got).toEqual({ enable: B, disable: B, install: B, clear: B, afterRestore: B });
    expect(e.jitStats().pagesCompiled).toBe(2);
  });
});

test('a page releases its slot when it is freed, and the slot is named again', async ({ module }) => {
  const core = await loadCore({ module, jitSlots: 2 });
  using e = core.newEngine({ jit: { threshold: 0 } });
  load(e);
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
});

test('the default compiles on page entry 30001, including after re-enabling', ({ core }) => {
  using e = core.newEngine({ jit: {} }), cpu = e.newCpu();
  e.map(CODE, 4096, RWX);
  e.write(CODE, new Uint8Array(new Uint32Array([0x14000000]).buffer)); // b .
  cpu.state.pc = BigInt(CODE);
  const warmPage = (compiled: number): void => {
    cpu.run({ budget: 30000 });
    expect(e.jitStats().pagesCompiled).toBe(compiled);
    cpu.run({ budget: 1 });
    expect(e.jitStats().pagesCompiled).toBe(compiled + 1);
  };
  warmPage(0);
  e.jitDisable();
  cpu.run({ budget: 30001 });
  expect(e.jitStats().pagesCompiled).toBe(1);
  e.jitEnable();
  warmPage(1);
});

// Without shared memory the entries of the engine's cpus into a page add up (jit.h, threshold); tests/unit/test_threads.cpp has the cpus of the
// build with shared memory, which count their own.
test('a page is compiled after threshold entries, those of all cpus together', ({ core }) => {
  using e = core.newEngine({ jit: { threshold: 3 } });
  // P0: b P1. P1: brk #0. A run from P0 enters each page once and stops in P1.
  e.map(CODE, 0x2000, RWX);
  e.write(CODE, new Uint8Array(new Uint32Array([0x14000400]).buffer));
  e.write(P1, new Uint8Array(new Uint32Array([0xd4200000]).buffer));
  using a = e.newCpu(), b = e.newCpu();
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
});

// Each of 33 pages is a brk, so that a run enters one page once. The first 32 are compiled at the entry after the threshold.
test.for<[string, EngineOptions, number, number]>([
  ['twice the threshold of entries', { jit: { threshold: 2 } }, 3, 5],
  ['the threshold of entries while it records', { jit: { threshold: 2 }, aotRecord: () => {} }, 3, 3],
  ['one entry at threshold 0', { jit: { threshold: 0 } }, 1, 1],
])('after 32 compiled pages the next needs %s', ([, options, first, next], { core }) => {
  using e = core.newEngine(options);
  using cpu = e.newCpu();
  e.map(CODE, 33 * 4096, RWX);
  for (let i = 0; i < 33; i++) e.write(CODE + 4096 * i, new Uint8Array(new Uint32Array([0xd4200000]).buffer));
  const enter = (page: number, times: number): void => {
    for (let i = 0; i < times; i++) {
      cpu.state.pc = BigInt(CODE + 4096 * page);
      expect(cpu.run()).toMatchObject({ kind: 'fault', fault: 'brk' });
    }
  };
  for (let page = 0; page < 32; page++) enter(page, first);
  expect(e.jitStats().pagesCompiled).toBe(32);
  enter(32, next - 1);
  expect(e.jitStats().pagesCompiled, 'one entry short').toBe(32);
  enter(32, 1);
  expect(e.jitStats().pagesCompiled).toBe(33);
});

test.for<[string, (e: Engine) => void]>([
  ['jitEnable', (e) => e.jitEnable({ threshold: 2 })],
  ['jitDisable and jitEnable', (e) => { e.jitDisable(); e.jitEnable({ threshold: 2 }); }],
])('after %s a page needs the threshold again', ([, forget], { core }) => {
  using e = core.newEngine({ jit: { threshold: 2 } });
  using cpu = e.newCpu();
  e.map(CODE, 33 * 4096, RWX);
  for (let i = 0; i < 33; i++) e.write(CODE + 4096 * i, new Uint8Array(new Uint32Array([0xd4200000]).buffer));
  const enter = (page: number, times: number): void => {
    for (let i = 0; i < times; i++) {
      cpu.state.pc = BigInt(CODE + 4096 * page);
      expect(cpu.run()).toMatchObject({ kind: 'fault', fault: 'brk' });
    }
  };
  for (let page = 0; page < 32; page++) enter(page, 3);
  expect(e.jitStats().pagesCompiled).toBe(32);
  forget(e);
  enter(32, 3);
  expect(e.jitStats().pagesCompiled).toBe(33);
});

test('after armu_jit_after_restore in a fresh instance a page needs the threshold again', async ({ module, onTestFinished }) => {
  const a = await loadCore({ module, jitSlots: 32 });
  using e = a.newEngine({ jit: { threshold: 2 } });
  using cpu = e.newCpu();
  e.map(CODE, 33 * 4096, RWX);
  for (let i = 0; i < 33; i++) e.write(CODE + 4096 * i, new Uint8Array(new Uint32Array([0xd4200000]).buffer));
  for (let page = 0; page < 32; page++) {
    for (let i = 0; i < 3; i++) {
      cpu.state.pc = BigInt(CODE + 4096 * page);
      expect(cpu.run()).toMatchObject({ kind: 'fault', fault: 'brk' });
    }
  }
  expect(e.jitStats().pagesCompiled).toBe(32);
  // The runs after the restore start at the last page, and its brk leaves the pc there.
  cpu.state.pc = BigInt(CODE + 4096 * 32);
  const out = raw(a).malloc(176);
  onTestFinished(() => raw(a).release(out));
  const bytes = new Uint8Array(raw(a).memory.buffer).slice();
  const b = await loadCore({ module, jitSlots: 0 });
  const t = raw(b).x.__indirect_function_table, wide = raw(b).wide, mem = raw(b).memory;
  const first = Number(t.grow((wide ? 8n : 8) as number));
  const grow = (bytes.length - mem.buffer.byteLength) / 65536;
  if (grow > 0) mem.grow((wide ? BigInt(grow) : grow) as number);
  new Uint8Array(mem.buffer).set(bytes);
  expect(call(b, 'armu_jit_after_restore', ptr(e))).toBe(0);
  expect(call(b, 'armu_jit_slots', first, 8)).toBe(0);
  const ev = (cpu as unknown as { event: number }).event;
  for (let i = 0; i < 3; i++) expect(call(b, 'armu_cpu_run', ptr(cpu), 0n, 0, raw(b).big(ev))).toBe(0);
  const v = new DataView(mem.buffer);
  v.setUint32(out, 176, true);
  expect(call(b, 'armu_jit_stats', ptr(e), raw(b).big(out))).toBe(0);
  expect(v.getBigUint64(out + 8, true), 'pages_compiled').toBe(33n);
});

test('a page needs at most 256 times the threshold', ({ core }) => {
  using e = core.newEngine({ jit: { threshold: 1 } });
  using cpu = e.newCpu();
  e.map(CODE, 289 * 4096, RWX);
  for (let i = 0; i < 289; i++) e.write(CODE + 4096 * i, new Uint8Array(new Uint32Array([0xd4200000]).buffer));
  const enter = (page: number, times: number): void => {
    for (let i = 0; i < times; i++) {
      cpu.state.pc = BigInt(CODE + 4096 * page);
      expect(cpu.run()).toMatchObject({ kind: 'fault', fault: 'brk' });
    }
  };
  for (let page = 0; page < 288; page++) enter(page, 257);
  expect(e.jitStats().pagesCompiled).toBe(288);
  enter(288, 256);
  expect(e.jitStats().pagesCompiled, 'one entry short').toBe(288);
  enter(288, 1);
  expect(e.jitStats().pagesCompiled).toBe(289);
});

// The entries of the table, each as null or the function it holds.
const entries = (t: WebAssembly.Table, wide: boolean, from: number, to: number): unknown[] =>
  Array.from({ length: to - from }, (_, k) => t.get((wide ? BigInt(from + k) : from + k) as number));

describe('the range of slots', () => {
  test('holds every slot compiled code takes, at the end of the table', async ({ module }) => {
    const core = await loadCore({ module, jitSlots: 16 });
    const t = raw(core).x.__indirect_function_table, end = Number(t.length), first = end - 16, wide = raw(core).wide;
    const own = entries(t, wide, 0, first);
    {
      using e = core.newEngine({ jit: { threshold: 0 } });
      load(e);
      using cpu = e.newCpu();
      cpu.state.setX(21, BigInt(ROUNDS));
      cpu.state.pc = BigInt(CODE);
      expect(cpu.run({ budget: 2000 }).kind).toBe('yield');
      expect(e.jitStats().livePages).toBe(2);
      expect(Number(t.length), 'the table did not grow').toBe(end);
      expect(entries(t, wide, 0, first), 'the module\'s own entries stay').toEqual(own);
      expect(entries(t, wide, first, end).filter((f) => f !== null).length, 'the two pages are in the range').toBe(2);
    }
    expect(entries(t, wide, first, end).every((f) => f === null)).toBe(true);
  });

  test('leaves a page interpreted when every slot is taken', async ({ module }) => {
    const core = await loadCore({ module, jitSlots: 1 });
    using e = core.newEngine({ jit: { threshold: 0 } });
    load(e);
    expect(loop(e)).toBe(WANT);
    const s = e.jitStats();
    expect(s.pagesCompiled, 'one page has the slot').toBe(1);
    expect(s.workerRefusals).toBe(0);
    expect(s.workerKeyFailures).toBe(0);
    expect(s.pagesNoSlot, 'the other stays interpreted').toBeGreaterThan(0);
    expect(s.pagesRefused).toBe(0);
  });

  test('counts a page that finds no slot once, whether installed code or the compiler wants it', async ({ module }) => {
    const pages: AotPage[] = [];
    {
      using r = (await loadCore({ module })).newEngine({ jit: { threshold: 0 }, aotRecord: (p) => pages.push(p) });
      load(r);
      expect(loop(r)).toBe(WANT);
    }
    expect(pages.length).toBe(2);
    // The installed module holds both pages and needs two slots, of which there is one; the engine compiles as well, into that one.
    using e = (await loadCore({ module, jitSlots: 1 })).newEngine({ aot: install(pages, 2), jit: { threshold: 0 } });
    load(e);
    {
      using cpu = e.newCpu();
      cpu.state.setX(21, 1n);
      cpu.state.pc = BigInt(CODE);
      expect(cpu.run()).toMatchObject({ kind: 'fault', fault: 'brk' });
      expect(e.jitStats()).toMatchObject({ aotMatches: 1, aotLoads: 0, pagesCompiled: 1, pagesNoSlot: 0 });
    }
    expect(loop(e)).toBe(WANT);
    const s = e.jitStats();
    expect(s.aotMatches, 'installed code was found for both pages').toBe(2);
    expect(s.pagesCompiled, 'one page took the slot').toBe(1);
    expect(s.pagesNoSlot, 'the other found none, and is counted once').toBe(1);
  });

  test('is needed before compiled code, and is given once', async ({ module, onTestFinished }) => {
    const core = await loadCore({ module, jitSlots: 0 });
    const t = raw(core).x.__indirect_function_table;
    const state = (f: () => unknown): void => expect(f).toThrow(expect.objectContaining({ code: 'ERR_ARMUSER_STATE' }));
    state(() => core.newEngine({ jit: { threshold: 0 } }));
    {
      using plain = core.newEngine({});
      load(plain);
      state(() => plain.jitEnable());
      const entry = raw(core).malloc(24);
      onTestFinished(() => raw(core).release(entry));
      new Uint8Array(raw(core).memory.buffer, entry, 24).fill(0);
      expect(call(core, 'armu_aot_install', ptr(plain), raw(core).big(entry), 1), 'armu_aot_install refuses').toBe(-4105);
    }
    const first = Number(t.grow((raw(core).wide ? 4n : 4) as number));
    expect(call(core, 'armu_jit_slots', 0, 4), 'slot 0 is no slot').toBe(-4097);
    expect(call(core, 'armu_jit_slots', first, 0)).toBe(-4097);
    expect(call(core, 'armu_jit_slots', 0xfffffffe, 4), 'a range past the last index').toBe(-4097);
    expect(call(core, 'armu_jit_slots', first, 4)).toBe(0);
    expect(call(core, 'armu_jit_slots', first, 4), 'the instance has its range').toBe(-4100);
    using e = core.newEngine({ jit: { threshold: 0 } });
    load(e);
    expect(loop(e)).toBe(WANT);
    expect(e.jitStats().pagesCompiled).toBe(2);
  });
});

test('max_code_bytes bounds the emitted bytes of the live pages', ({ core }) => {
  let all: JitStats;
  {
    using full = core.newEngine({ jit: { threshold: 0 } });
    load(full);
    loop(full);
    all = full.jitStats();
  }
  using e = core.newEngine({ jit: { threshold: 0, maxCodeBytes: all.codeBytes - 1 } });
  load(e);
  expect(loop(e)).toBe(WANT);
  const s: JitStats = e.jitStats();
  expect(s.pagesCompiled, 'one page fits, the other does not').toBe(1);
  expect(s.pagesOverBudget).toBeGreaterThan(0);
  expect(s.codeBytes).toBeLessThanOrEqual(all.codeBytes - 1);
});

// The whole memory of one instance, written into a fresh instance of the same module, as a snapshot is: the slots the first instance filled are
// empty in the second, and armu_jit_after_restore makes the engine compile its pages again there, in the range of the second instance, which
// holds entries of its own where the first had its range.
test('a copy of the memory in a fresh instance runs after armu_jit_after_restore, in the range of that instance', async ({ module, onTestFinished }) => {
  const a = await loadCore({ module, jitSlots: 8 });
  const writer = Number(raw(a).x.__indirect_function_table.length) - 8;
  using e = a.newEngine({ jit: { threshold: 0 } });
  load(e);
  using cpu = e.newCpu();
  cpu.state.setX(21, BigInt(ROUNDS));
  cpu.state.pc = BigInt(CODE);
  expect(cpu.run({ budget: 2000 }).kind).toBe('yield');
  expect(e.jitStats().livePages).toBe(2);
  const out = raw(a).malloc(176);
  onTestFinished(() => raw(a).release(out));
  const bytes = new Uint8Array(raw(a).memory.buffer).slice();
  const b = await loadCore({ module, jitSlots: 0 });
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

test('the JIT configuration accepts complete members and zero extensions', ({ core, onTestFinished }) => {
  using e = core.newEngine();
  const r = raw(core), cfg = r.malloc(65537);
  onTestFinished(() => r.release(cfg));
  checkJitConfig(r.memory, cfg, () => call(core, 'armu_jit_enable', ptr(e), r.big(cfg)));
});

test('a compiled branch to a hostcall checks budget, attention and the restored state', async ({ module }) => {
  const core = await loadCore({ module, jitSlots: 8 });
  using e = core.newEngine({ jit: { threshold: 0 } }), cpu = e.newCpu();
  e.mapDirect(CODE, 4096, RWX);
  e.write(CODE, new Uint8Array(new Uint32Array([0xd61f0280]).buffer)); // br x20
  e.setHostcallRegion(P1, 4096);
  cpu.state.pc = BigInt(CODE);
  cpu.state.setX(20, P1);
  cpu.state.setX(30, CODE);
  const saved = cpu.state.save();
  const host = { kind: 'hostcall', addr: BigInt(P1) };
  expect(cpu.run()).toEqual(host);
  expect(e.jitStats().insns).toBe(1);
  core.memory.grow(raw(core).big(1) as number);
  expect(cpu.run()).toEqual(host);
  expect(cpu.state.pc).toBe(BigInt(CODE));
  const state = Number(raw(core).x.armu_cpu_state_ptr(ptr(cpu)));
  const bytes = new DataView(raw(core).memory.buffer);
  for (const offset of [280, 284, 288, 292, 816, 1020]) {
    bytes.setUint32(state + offset, 1 << 12, true);
    expect(() => cpu.run()).toThrow(RangeError);
    bytes.setUint32(state + offset, 0, true);
  }
  expect(cpu.run({ budget: 1 })).toEqual({ kind: 'yield', reason: 'budget' });
  expect(cpu.state.pc).toBe(BigInt(P1));
  e.setBreakpoints([P1]);
  expect(cpu.run()).toEqual({ kind: 'breakpoint', addr: BigInt(P1) });
  e.setBreakpoints([]);
  expect(cpu.run()).toEqual(host);
  cpu.state.restore(saved);
  const r = raw(core), table = r.x.__indirect_function_table;
  const slot = r.big(Number(table.length) - 8) as number;
  const compiled = table.get(slot)!;
  table.set(slot, dispatcher(core, (...args) => {
    const result = compiled(...args);
    cpu.requestStop();
    return result;
  }));
  expect(cpu.run()).toEqual({ kind: 'yield', reason: 'stop-request' });
  expect(cpu.state.pc).toBe(BigInt(P1));
  table.set(slot, compiled);
  cpu.state.setX(30, CODE + 12);
  expect(cpu.run()).toEqual(host);
  expect(cpu.state.pc).toBe(BigInt(CODE + 12));
});

test('a linked miss discards its request when the destination is replaced', async ({ module }) => {
  const core = await loadCore({ module, jitSlots: 8 });
  using e = core.newEngine({ jit: { threshold: 0 } }), cpu = e.newCpu(), writer = e.newCpu();
  const table = raw(core).x.__indirect_function_table;
  const run = (pc: number): void => {
    cpu.state.pc = BigInt(pc);
    expect(cpu.run()).toMatchObject({ kind: 'fault', fault: 'brk' });
  };
  e.mapDirect(CODE, 3 * 4096, RWX);
  const put = (pc: number, words: number[]): void => e.write(pc, new Uint8Array(new Uint32Array(words).buffer));
  put(CODE, [0xd61f0000]); // br x0
  put(P1, [0xd4200000, 0xd4200000]);
  put(P1 + 4096, [0xb9000001, 0xd50b7520, 0xd4200000]); // str w1, [x0]; ic ivau, x0; brk
  run(P1);
  for (let i = 0; i < 255; i++) run(P1 + 4);
  cpu.state.setX(0, BigInt(P1));
  run(CODE);
  const slot = raw(core).big(Number(table.length) - 8) as number;
  const original = table.get(slot)!;
  let retired = false;
  const wrapped = dispatcher(core, (...args) => {
    const result = original(...args);
    expect(result).toBe(2);
    table.set(slot, original);
    writer.state.pc = BigInt(P1 + 4096);
    writer.state.setX(0, BigInt(P1));
    writer.state.setX(1, 0xd4200020n);
    expect(writer.run({ exact: true })).toMatchObject({ kind: 'fault', fault: 'brk' });
    writer.state.pc = BigInt(P1);
    expect(writer.run({ exact: true })).toMatchObject({ kind: 'fault', insn: 0xd4200020 });
    cpu.requestStop();
    retired = true;
    return result;
  });
  table.set(slot, wrapped);
  cpu.state.setX(0, BigInt(P1 + 4));
  cpu.state.pc = BigInt(CODE);
  expect(cpu.run().kind).toBe('yield');
  expect(retired).toBe(true);
  expect(e.jitStats().pagesRefused).toBe(0);
  run(P1);
  const before = e.jitStats().misses;
  run(P1 + 4);
  expect(e.jitStats().misses).toBe(before + 1);
});

test.for([false, true])('promotion resets the miss batch and refused size (retry old request = %s)', async (retryOld, { module }) => {
  const slots = 4, core = await loadCore({ module, jitSlots: slots });
  const table = raw(core).x.__indirect_function_table;
  const at = (i: number) => raw(core).big(Number(table.length) - slots + i) as number;
  const distant = CODE + 64 * 4096, words = new Uint8Array(new Uint32Array(3).fill(0xd4200000).buffer);
  let cap = 0;
  for (const probe of [true, false]) {
    using e = core.newEngine({ jit: { threshold: 0, maxCodeBytes: cap, groupPages: true } }), cpu = e.newCpu();
    const run = (pc: number): void => {
      cpu.state.pc = BigInt(pc);
      expect(cpu.run()).toMatchObject({ kind: 'fault', fault: 'brk' });
    };
    e.map(CODE, 8192, RWX);
    e.map(distant, 4096, RWX);
    for (const pc of [CODE, P1, distant]) e.write(pc, words);
    run(CODE);
    const old = table.get(at(0))!;
    run(distant);
    if (probe) {
      cap = e.jitStats().codeBytes;
      continue;
    }
    for (let i = 0; i < 259; i++) run(CODE + 4);
    expect(e.jitStats()).toMatchObject({ pagesOverBudget: 1, pagesCompiled: 2 });
    e.unmap(distant, 4096);
    run(P1);
    run(CODE + 4);
    expect(e.jitStats()).toMatchObject({ pagesCompiled: 4, misses: 259 });
    if (retryOld) {
      table.set(at(2), old);
    } else {
      e.unmap(P1, 4096);
    }
    const pc = CODE + (retryOld ? 4 : 8);
    for (let i = 0; i < 255; i++) run(pc);
    expect(e.jitStats()).toMatchObject({ pagesCompiled: 4, pagesOverBudget: 1 });
    run(pc);
    expect(e.jitStats()).toMatchObject({ pagesCompiled: retryOld ? 4 : 5, pagesOverBudget: retryOld ? 2 : 1, misses: 515 });
    if (!retryOld) {
      run(pc);
      expect(e.jitStats().misses).toBe(515);
    }
  }
});

test('extension size follows the decoded ADR after a guest store of MOVZ', ({ core }) => {
  const size = (store: boolean): number => {
    using e = core.newEngine({ jit: { threshold: 0 } }), cpu = e.newCpu();
    const run = (pc: number, exact = false): void => {
      cpu.state.pc = BigInt(pc);
      expect(cpu.run({ exact })).toMatchObject({ kind: 'fault', fault: 'brk' });
    };
    e.mapDirect(CODE, 8192, RWX);
    e.write(CODE, new Uint8Array(new Uint32Array([0xd4200000, 0x10ffffe0, 0xd4200000]).buffer));
    e.write(P1, new Uint8Array(new Uint32Array([0xb9000022, 0xd4200000]).buffer));
    run(CODE);
    if (store) {
      cpu.state.setX(1, BigInt(CODE + 4));
      cpu.state.setX(2, 0xd2a00020n); // movz x0, #1, lsl #16
      run(P1, true);
    }
    for (let i = 0; i < 257; i++) run(CODE + 4);
    expect(cpu.state.x(0)).toBe(BigInt(CODE));
    expect(e.jitStats().pagesCompiled).toBe(2);
    return e.jitStats().codeBytes;
  };
  expect(size(true)).toBe(size(false));
});

test.for(['move', 'shrink'])('a hostcall hole keeps a refused size until the range changes (%s)', (change, { core }) => {
  const hole = P1 - 4;
  let cap = 0;
  for (const probe of [true, false]) {
    using e = core.newEngine({ jit: { threshold: 0, maxCodeBytes: cap } }), cpu = e.newCpu();
    e.map(CODE, 4096, RWX);
    e.write(CODE, new Uint8Array(new Uint32Array([0xd4200000, 0xd4200000]).buffer));
    e.write(hole, new Uint8Array(new Uint32Array([0xd4200000]).buffer));
    e.setHostcallRegion(hole - 1, 9);
    const run = (pc: number) => {
      cpu.state.pc = BigInt(pc);
      return cpu.run();
    };
    run(CODE);
    if (probe) {
      cap = e.jitStats().codeBytes;
      continue;
    }
    for (let i = 0; i < 256 + 32767; i++) run(CODE + 4);
    expect(e.jitStats()).toMatchObject({ pagesCompiled: 1, pagesOverBudget: 1, misses: 256 + 32767 });
    if (change === 'move') e.setHostcallRegion(P1 + 4096 - 1, 9);
    else e.setHostcallRegion(P1, 4);
    cpu.state.pc = BigInt(hole);
    expect(cpu.run({ exact: true })).toMatchObject({ kind: 'fault', fault: 'brk', addr: BigInt(hole) });
    for (let i = 0; i < 32767; i++) run(CODE + 4);
    expect(e.jitStats()).toMatchObject({ pagesCompiled: 1, pagesOverBudget: 2, misses: 256 + 2 * 32767 });
  }
});

test('an unrecordable page remembers the refused size of its decoded entries', ({ core }) => {
  let cap = 0;
  for (const probe of [true, false]) {
    const pages: AotPage[] = [];
    using e = core.newEngine({ jit: { threshold: 0, maxCodeBytes: cap }, aotRecord: (p) => pages.push(p) }), cpu = e.newCpu();
    e.mapDirect(CODE, 8192, RWX);
    e.write(CODE, new Uint8Array(new Uint32Array([0xd503201f, 0x10ffffe0, 0xd4200000]).buffer));
    e.write(P1, new Uint8Array(new Uint32Array([0xb9000022, 0xd4200000]).buffer));
    cpu.state.pc = BigInt(CODE);
    cpu.run();
    expect(pages).toHaveLength(1);
    if (probe) {
      cap = e.jitStats().codeBytes;
      continue;
    }
    cpu.state.setX(1, BigInt(CODE + 4));
    cpu.state.setX(2, 0xd2a00020n);
    cpu.state.pc = BigInt(P1);
    cpu.run({ exact: true });
    for (let i = 0; i < 256 + 32767; i++) {
      cpu.state.pc = BigInt(CODE + 4);
      cpu.run();
    }
    expect(e.jitStats()).toMatchObject({ pagesCompiled: 1, pagesOverBudget: 1, misses: 256 + 32767 });
    expect(cpu.state.x(0)).toBe(BigInt(CODE));
  }
});

test.for([0x80000000, 0xffffffff])('warm-up compiles on the entry after threshold %i', async (threshold, { module }) => {
  const core = await loadCore({ module, jitSlots: 1 });
  using e = core.newEngine({ jit: { threshold: 0 } }), cpu = e.newCpu();
  const table = raw(core).x.__indirect_function_table, slot = raw(core).big(Number(table.length) - 1) as number;
  const run = (): void => {
    cpu.state.pc = BigInt(CODE);
    expect(cpu.run()).toMatchObject({ kind: 'fault', fault: 'brk' });
  };
  e.map(CODE, 4096, RWX);
  e.write(CODE, new Uint8Array(new Uint32Array([0xd4200000]).buffer));
  run();
  let heat = 0;
  const original = table.get(slot)!;
  table.set(slot, dispatcher(core, (st, ctx, word) => {
    heat = pageHeat(core, ctx);
    return original(st, ctx, word);
  }));
  run();
  expect(heat).toBeGreaterThan(0);
  e.jitEnable({ threshold });
  run();
  new DataView(raw(core).memory.buffer).setUint32(heat, threshold - 1, true);
  run();
  expect(e.jitStats().pagesCompiled).toBe(1);
  run();
  expect(e.jitStats().pagesCompiled).toBe(2);
});

test('installed pages resume at the branch target after a budget stop', ({ core }) => {
  const pages: AotPage[] = [];
  using rec = core.newEngine({ jit: { threshold: 0 }, aotRecord: p => pages.push(p) });
  load(rec);
  expect(loop(rec)).toBe(WANT);
  using e = core.newEngine({ jit: { threshold: 0 }, aot: install(pages) }), cpu = e.newCpu();
  load(e);
  cpu.state.pc = BigInt(CODE);
  cpu.state.setX(21, 2n);
  expect(cpu.run({ budget: 3 })).toEqual({ kind: 'yield', reason: 'budget' });
  expect(cpu.state.pc).toBe(BigInt(P1));
  expect(e.jitStats().insns).toBe(3);
  cpu.requestStop();
  expect(cpu.run()).toEqual({ kind: 'yield', reason: 'stop-request' });
  expect(cpu.state.pc).toBe(BigInt(P1));
  expect(cpu.run({ budget: 1, exact: true })).toEqual({ kind: 'yield', reason: 'budget' });
  expect(cpu.state.pc).toBe(BigInt(P1 + 4));
  expect(cpu.state.x(12)).toBe(1n);
  expect(cpu.run()).toMatchObject({ kind: 'fault', fault: 'brk', addr: BigInt(CODE + 12) });
  expect(cpu.state.x(12)).toBe(1n);
});

test.for(['jit', 'disabled', 'aot'])('installed entries are published once when extension is enabled (%s)', async (mode, { module, aotModule }) => {
  const recorder = await loadCore({ module }), pages: AotPage[] = [];
  const words = new Uint8Array(new Uint32Array([0xd503201f, 0xd503201f, 0xd4200000]).buffer);
  {
    using rec = recorder.newEngine({ jit: { threshold: 0 }, aotRecord: (p) => pages.push(p) }), writer = rec.newCpu();
    rec.map(CODE, 4096, RWX);
    rec.write(CODE, words);
    writer.state.pc = BigInt(CODE);
    writer.run();
  }
  const core = await loadCore({ module: mode === 'aot' ? aotModule : module, jitSlots: 2 });
  using e = core.newEngine({ jit: mode === 'jit' ? { threshold: 0 } : undefined, aot: install(pages) }), cpu = e.newCpu();
  const run = (pc: number): void => {
    cpu.state.pc = BigInt(pc);
    expect(cpu.run()).toMatchObject({ kind: 'fault', fault: 'brk' });
  };
  e.map(CODE, 4096, RWX);
  e.write(CODE, words);
  run(CODE);
  const table = raw(core).x.__indirect_function_table, slot = raw(core).big(Number(table.length) - 2) as number;
  const original = table.get(slot)!;
  table.set(slot, dispatcher(core, (st, ctx, word) => {
    const view = new DataView(raw(core).memory.buffer), want = pageHeat(core, ctx) + 4;
    const previous = view.getUint32(want, true);
    expect(previous & 1).toBe(mode === 'jit' ? 1 : 0);
    view.setUint32(want, previous & ~1, true);
    const result = original(st, ctx, word);
    expect(view.getUint32(want, true) & 1).toBe(0);
    view.setUint32(want, previous, true);
    return result;
  }));
  run(CODE + 4);
  run(CODE + 4);
  expect(e.jitStats()).toMatchObject({ aotMatches: 1, misses: 2 });
});

test('resetting a refused slot retries initial compilation on the decoded page', async ({ module }) => {
  const core = await loadCore({ module, jitSlots: 1 });
  using e = core.newEngine({ jit: { threshold: 0, maxCodeBytes: 1 } }), cpu = e.newCpu();
  e.map(CODE, 4096, RWX);
  e.write(CODE, new Uint8Array(new Uint32Array([0xd4200000]).buffer));
  const run = (): void => {
    cpu.state.pc = BigInt(CODE);
    expect(cpu.run()).toMatchObject({ kind: 'fault', fault: 'brk' });
  };
  run();
  run();
  expect(e.jitStats()).toMatchObject({ pagesOverBudget: 1, pagesCompiled: 0 });
  e.jitEnable({ threshold: 0 });
  run();
  expect(e.jitStats()).toMatchObject({ pagesOverBudget: 1, pagesCompiled: 1 });
});

test('an occupied slot refuses without counting a failure or delaying another page', ({ core }) => {
  using e = core.newEngine({ jit: { threshold: 0 } });
  using cpu = e.newCpu();
  e.map(CODE, 3 * 4096, RWX);
  const occupied = vi.spyOn(raw(core).x.__indirect_function_table, 'get').mockReturnValue(dispatcher(core, () => 0));
  try {
    for (const addr of [CODE, P1]) {
      cpu.state.pc = BigInt(addr);
      expect(cpu.run().kind).toBe('fault');
    }
  } finally {
    occupied.mockRestore();
  }
  cpu.state.pc = BigInt(P1 + 4096);
  expect(cpu.run().kind).toBe('fault');
  expect(e.jitStats()).toMatchObject({ loadFailures: 0, lastFailure: 0, failureSerial: 0, livePages: 1 });
});

test('a locally deferred installed page is looked up again on its next entry', ({ core }) => {
  const pages: AotPage[] = [];
  {
    using recorder = core.newEngine({ jit: { threshold: 0 }, aotRecord: (p) => pages.push(p) });
    fillRange(recorder, 1);
  }
  using e = core.newEngine({ aot: install(pages) });
  using cpu = e.newCpu();
  e.map(CODE, 3 * 4096, RWX);
  for (const addr of [CODE, P1, P1 + 4096]) e.write(addr, new Uint8Array(new Uint32Array([0xd4200000]).buffer));
  const run = (addr: number) => {
    cpu.state.pc = BigInt(addr);
    expect(cpu.run().kind).toBe('fault');
  };
  const fault = vi.spyOn(WebAssembly, 'Instance').mockImplementation(() => { throw new Error('instance failed'); });
  try {
    run(CODE);
    run(P1);
  } finally {
    fault.mockRestore();
  }
  run(P1 + 4096);
  expect(e.jitStats()).toMatchObject({ loadFailures: 2, aotLoads: 0 });
  run(P1 + 4096);
  expect(e.jitStats()).toMatchObject({ aotLoads: 1, aotLookups: 4 });
});

test.for(['direct', 'veneer', 'veneer only'])('a stop arriving on entry to a short call: %s', async (form, { module }) => {
  const core = await loadCore({ module, jitSlots: 8 });
  using e = core.newEngine(), cpu = e.newCpu();
  e.mapDirect(CODE, 3 * 4096, RWX);
  const write = (at: number, words: number[]): void => e.write(at, new Uint8Array(new Uint32Array(words).buffer));
  write(CODE, [form === 'direct' ? 0x94000800 : 0x94000400, 0xd4200000]); // bl veneer; brk
  write(P1, [0x14000400]); // b leaf
  const only = form === 'veneer only';
  write(P1 + 4096, only ? [0xd2800020, 0xd65f03c0] : [0xf9400020, 0xd65f03c0]); // ldr x0, [x1]; ret
  cpu.state.setX(1, CODE);
  cpu.state.pc = BigInt(CODE);
  const start = cpu.state.save();
  expect(cpu.run()).toMatchObject({ kind: 'fault', fault: 'brk' });
  e.jitEnable({ threshold: 0 });
  cpu.state.restore(start);
  expect(cpu.run()).toMatchObject({ kind: 'fault', fault: 'brk' });
  expect(e.jitStats()).toMatchObject({ pagesCompiled: only ? 2 : 1, links: only ? 1 : 0 });
  const r = raw(core), table = r.x.__indirect_function_table;
  const slot = r.big(Number(table.length) - 8) as number;
  const compiled = table.get(slot)!;
  table.set(slot, dispatcher(core, (...args) => {
    cpu.requestStop();
    return compiled(...args);
  }));
  cpu.state.restore(start);
  expect(cpu.run()).toEqual({ kind: 'yield', reason: 'stop-request' });
  expect(cpu.state.pc).toBe(BigInt(form === 'direct' ? P1 + 4096 : P1));
  expect(cpu.state.x(30)).toBe(BigInt(CODE + 4));
  expect(cpu.state.x(0)).toBe(0n);
  table.set(slot, compiled);
});

test.for([0, 1])('switching recording from %i inside a load affects the next compile', (initial, { core }) => {
  const bases: bigint[] = [];
  using e = core.newEngine({ jit: { threshold: 0 }, aotRecord: (page) => bases.push(page.base) });
  load(e);
  expect(call(core, 'armu_jit_record', ptr(e), initial)).toBe(0);
  const table = raw(core).x.__indirect_function_table;
  const set = table.set.bind(table);
  let enabled: number | undefined;
  const hook = vi.spyOn(table, 'set').mockImplementationOnce((slot, fn) => {
    enabled = call(core, 'armu_jit_record', ptr(e), 1 - initial);
    set(slot, fn);
  });
  try {
    expect(loop(e)).toBe(WANT);
    expect(enabled).toBe(0);
    expect(bases).toEqual([BigInt(initial ? CODE : P1)]);
  } finally {
    hook.mockRestore();
  }
});

test('an empty slot after installation counts as a load failure', ({ core }) => {
  using e = core.newEngine({ jit: { threshold: 0 } });
  load(e);
  const hook = vi.spyOn(raw(core).x.__indirect_function_table, 'set').mockImplementation(() => {});
  try {
    expect(loop(e)).toBe(WANT);
    expect(e.jitStats()).toMatchObject({ lastFailure: 4, loadFailures: 2 });
  } finally {
    hook.mockRestore();
  }
});
