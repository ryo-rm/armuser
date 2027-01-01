// The settings of compiled code belong to the session (linux.h, "Compiled code"; the options jit, aot, aotRecord and compile of start and restore):
// they reach every process the run makes, two runs of one instance keep their own settings and counters, a restore takes the settings it is
// given and no others, installed code runs where nothing can be compiled, a module that leaves a slot empty or writes past its own is refused, and the command line
// records a run and runs from what it recorded. Every run prints what the run without compiled code prints (tests/e2e/guest/jit_spawn.c).
import { elf as armElf } from '../../../../tests/support/arm_guest.ts';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, expect } from 'vitest';
import { jitTest as base } from './fixtures.ts';
import { packAot, readAot, type AotPage } from '@armuser/core';
import { drive, fingerprint, restore, start, type CompiledCodeOptions, type JitStats, type Outcome, type Session, type Snapshot } from '@armuser/linux';
import { COMPACT_FORMAT, compactPageSource } from '@armuser/linux/snapshot';
import { MemoryFs, memoryHost } from '@armuser/linux/host-memory';
import { aotSection, countAccessHelpers, indexOf, trapAccessHelpers, withIndex, withoutIndex } from '../../../../tests/support/aot.ts';
import { movz, SVC, tinyElf } from '../../../../tests/support/guest.ts';
import { checkJitConfig } from '../../../../tests/support/jit.ts';
import { checkJitLoader } from '../../../../tests/support/jit_loader.ts';

const MEMORY = 64 << 20;

// At this threshold the parent of a child, which forks, waits and prints, compiles nothing: what is compiled is the child's loop.
const CHILD_ONLY = { threshold: 500 };
// The smallest module: instantiated as an installed module it fills no slot.
const EMPTY_MODULE = new Uint8Array([0, 0x61, 0x73, 0x6d, 1, 0, 0, 0]);

const test = base
  .extend('hostOf', ({ jitElf: elf }) => function (out: string[], stdin: Uint8Array | ReadableStream<Uint8Array> = new Uint8Array()): ReturnType<typeof memoryHost> {
    const m = new MemoryFs();
    m.add('/app', 'dir', { mode: 0o755 });
    m.add('/app/g', 'file', { mode: 0o755, bytes: elf });
    return memoryHost({ fs: m, stdin, stdout: (b) => out.push(new TextDecoder().decode(b)), stderr: (b) => process.stderr.write(b) });
  })
  .extend('secondRun', ({ jitElf: elf }) => function (a: Session, mode: string): { b: Session; p: number | bigint } {
    const { m, host } = a as Inside;
    const none = (m as Inside['m'] & { wide: boolean }).wide ? 0n : 0;   // a null pointer of the module
    const p = m._armu_wasm_linux_new(MEMORY >> 20, 0, 0, 0, 0n, 0n, 0n, 0, 0, 0, none, none, 0);
    const big = typeof p === 'bigint' ? BigInt : Number;
    const strings = new TextEncoder().encode(`/app/g\0${mode}\0`);
    const at = m._malloc(elf.length), sat = m._malloc(strings.length);
    m.HEAPU8.set(elf, at);
    m.HEAPU8.set(strings, sat);
    expect(m._armu_wasm_linux_exec(p, big(at), big(elf.length), big(sat), 2, 0)).toBe(0);
    return { b: new (a.constructor as new (...args: unknown[]) => Session)(m, p, null, undefined, host), p };
  })
  .extend('begin', ({ jitModules: modules, jitElf: elf, hostOf }) => async function (mode: string, code: CompiledCodeOptions, bytes = modules.jit, out: string[] = []): Promise<Session> {
    return start({ module: bytes, fingerprint: await fingerprint(bytes), elf, argv: ['/app/g', mode], host: hostOf(out), memoryBytes: MEMORY, ...code });
  })
  .extend('ran', ({ jitModules: modules, begin }) => async function (mode: string, code: CompiledCodeOptions = {}, bytes = modules.jit): Promise<Ran> {
    const out: string[] = [];
    using s = await begin(mode, code, bytes, out);
    const outcome = await drive(s);
    const stats = s.jitStats();

    return { outcome, out: out.join(''), stats };
  })
  .extend('recordedPages', ({ ran }) => async function (mode: string): Promise<AotPage[]> {
    const pages: AotPage[] = [];
    await ran(mode, { jit: { threshold: 0 }, aotRecord: (page) => void pages.push(page) });
    expect(pages.length, 'pages were recorded').toBeGreaterThan(0);
    return pages;
  })
  .extend('recordedBundle', ({ recordedPages }) => async (mode: string): Promise<WebAssembly.Module[]> => bundleOf(await recordedPages(mode)));

type Ran = { outcome: Outcome; out: string; stats: JitStats };

const same = (a: Ran, b: Ran): void => expect({ outcome: a.outcome, out: a.out }).toEqual({ outcome: b.outcome, out: b.out });
// Pages recorded (aotRecord), packed and compiled, two pages to a module. Two processes compile a page of the same words under one key: packAot keeps one.
const bundleOf = (pages: AotPage[]): WebAssembly.Module[] => packAot(pages, { maxPages: 2 }).map((m) => new WebAssembly.Module(m as Uint8Array<ArrayBuffer>));

describe('ARM bundles', () => {
  test('a compiler-free module runs the recorded page', async ({ compiledLinux, hostOf, begin }) => {
    const options = { elf: armElf, argv: ['/g'] };
    const expected: string[] = [], actual: string[] = [], pages: AotPage[] = [];
    using plain = await start({ ...compiledLinux.aot, ...options, host: hostOf(expected) });
    const outcome = await drive(plain);
    using seed = await start({ ...compiledLinux.jit, ...options, host: hostOf([]), jit: { threshold: 0 },
      aotRecord: (page) => void pages.push(page) });
    expect(await drive(seed)).toEqual(outcome);
    expect(pages).toHaveLength(1);
    const aot = bundleOf(pages);
    using replay = await start({ ...compiledLinux.aot, ...options, host: hostOf(actual), aot });
    expect(await drive(replay)).toEqual(outcome);
    expect(actual).toEqual(expected);
    const stats = replay.jitStats();
    expect(stats.aotMatches).toBeGreaterThan(0);
    expect(stats.aotMismatches).toBe(0);
    expect(stats.insns).toBeGreaterThan(0);
    expect(stats.pagesCompiled).toBe(0);
    await expect(begin('loop', { aot }, compiledLinux.aot.bytes)).rejects.toMatchObject({ code: 'ERR_ARMUSER_MODULE', message: expect.stringContaining('its version') });
  });

  test('refuses an AArch64 bundle', async ({ compiledLinux, recordedBundle }) => {
    await expect(start({ ...compiledLinux.aot, elf: armElf, argv: ['/g'], host: memoryHost(), aot: await recordedBundle('loop') }))
      .rejects.toMatchObject({ code: 'ERR_ARMUSER_MODULE', message: expect.stringContaining('its version') });
  });

  test('refuses grouped compilation', async ({ compiledLinux }) => {
    await expect(start({ ...compiledLinux.jit, elf: armElf, argv: ['/g'], host: memoryHost(), jit: { groupPages: true } }))
      .rejects.toMatchObject({ code: 'ERR_ARMUSER_UNIMPL', message: expect.stringContaining('armu_linux_jit_enable') });
  });
});

test('compiled stack accesses stay inline after the first touch', async ({ compiledLinux }) => {
  const elf = tinyElf([movz(1, 37), movz(2, 60000), 0xd14043e3, // sub x3, sp, #16, lsl #12
    0xf9000061, 0xf9400064, 0xf81f0fe4, 0xf94003e0, // str/ldr at x3, str x4, [sp, #-16]!, ldr x0, [sp]
    0x910043ff, 0xf1000442, 0x54ffff41, movz(8, 93), SVC]); // restore SP, decrement x2 and loop
  using s = await start({ ...compiledLinux.jit, elf, argv: ['/g'], host: memoryHost(), jit: { threshold: 64 },
    compile: (bytes) => new WebAssembly.Module(bytes.length === EMPTY_MODULE.length ? EMPTY_MODULE : trapAccessHelpers(bytes)) });
  expect(await drive(s)).toEqual({ kind: 'exit', code: 37 });
  expect(s.jitStats().insns).toBeGreaterThan(400000);
});

test('a remembered stack load still resolves every crossing of a page boundary', async ({ compiledLinux }) => {
  // Alternate the last aligned doubleword with one straddling the next page, at the same ldr.
  const elf = tinyElf([movz(2, 128), 0x910003e3, 0x9274cc63, 0xd1002063, // mov x3, sp; and x3, x3, #-4096; sub x3, x3, #8
    0xf9400061, 0xd27e0063, 0xf1000442, 0x54ffffa1, // ldr x1, [x3]; eor x3, x3, #4; subs x2, x2, #1; b.ne
    movz(0, 37), movz(8, 93), SVC]);
  const options = { ...compiledLinux.jit, elf, argv: ['/g'], memoryBytes: MEMORY };
  const pages: AotPage[] = [];
  using seed = await start({ ...options, host: memoryHost(), jit: { threshold: 0 }, aotRecord: (pg) => void pages.push(pg) });
  expect(await drive(seed)).toEqual({ kind: 'exit', code: 37 });
  using s = await start({ ...options, host: memoryHost() });
  const { m, p } = s as Inside;
  const counter = m._malloc(4);
  try {
    new DataView(m.HEAPU8.buffer).setUint32(counter, 0, true);
    m.compiled.apply(p, { aot: packAot(pages).map((bytes) => new WebAssembly.Module(countAccessHelpers(bytes, counter, typeof p === 'bigint', true))) });
    expect(await drive(s)).toEqual({ kind: 'exit', code: 37 });
    expect(s.jitStats().aotMatches).toBeGreaterThan(0);
    expect(new DataView(m.HEAPU8.buffer).getUint32(counter, true)).toBeGreaterThanOrEqual(64);
  } finally {
    m._free(counter);
  }
});

test.for(['installed', 'restored'] as const)('%s code bounds general helper calls per million compiled instructions', async (mode, { compiledLinux }) => {
  const elf = tinyElf([movz(1, 37), movz(2, 60000), 0xd10043ff, 0x910003e3, 0xf9000061,
    0xf9400060, 0xf1000442, 0x54ffffa1, movz(8, 93), SVC]);
  const build = compiledLinux.jit;
  const options = { ...build, elf, argv: ['/g'], memoryBytes: MEMORY, host: memoryHost() };
  const pages: AotPage[] = [];
  using seed = await start({ ...options, compactReserveBytes: 64 << 20, jit: { threshold: 0 }, aotRecord: (pg) => void pages.push(pg) });
  const snap = mode === 'restored' ? seed.compactSnapshot({ groupPages: 1 }) : undefined;
  if (!snap) expect(await drive(seed)).toEqual({ kind: 'exit', code: 37 });
  using s = snap
    ? await restore({ module: build.bytes, fingerprint: build.fingerprint, host: memoryHost(),
      snapshot: { format: COMPACT_FORMAT, head: snap.head }, pageSource: compactPageSource(snap) })
    : await start({ ...options, host: memoryHost() });
  const { m, p } = s as Inside;
  const counter = m._malloc(4);
  const instrument = (bytes: Uint8Array): WebAssembly.Module => new WebAssembly.Module(bytes.length === EMPTY_MODULE.length ? EMPTY_MODULE : countAccessHelpers(bytes, counter, typeof p === 'bigint', mode === 'installed'));
  try {
    new DataView(m.HEAPU8.buffer).setUint32(counter, 0, true);
    if (mode === 'installed') {
      m.compiled.apply(p, { aot: packAot(pages).map(instrument) });
    } else {
      m.compiled.apply(p, { jit: { threshold: 64 }, compile: instrument });
    }
    expect(await drive(s)).toEqual({ kind: 'exit', code: 37 });
    const stats = s.jitStats();
    expect(stats.insns).toBeGreaterThan(150000);
    if (mode === 'installed') {
      expect(stats.aotMatches).toBeGreaterThan(0);
      expect(stats.pagesCompiled).toBe(0);
    }
    const calls = new DataView(m.HEAPU8.buffer).getUint32(counter, true);
    expect(calls * 1e6 / stats.insns).toBeLessThan(50);
  } finally {
    m._free(counter);
  }
});

test('a cached guest piece checks the high address bits', async ({ compiledLinux }) => {
  const elf = tinyElf([0x910003e3, movz(2, 60000), 0xd2c00024, // mov x3, sp; movz x4, #1, lsl #32
    0xf9400060, 0xf1000442, 0x54ffffcc, 0x5400006b, // ldr x0, [x3]; subs x2, x2, #1; b.gt load; b.lt exit
    0x8b040063, 0x17fffffb, movz(8, 93), SVC]); // add x3, x3, x4; b load
  using s = await start({ ...compiledLinux.jit, elf, argv: ['/g'], host: memoryHost(), jit: { threshold: 64 } });
  expect(await drive(s)).toMatchObject({ kind: 'signal', signal: 'SIGSEGV' });
  expect(s.jitStats().insns).toBeGreaterThan(100000);
});

describe('the processes of a run', () => {
  test.for(['fork', 'exec'])('a process made by %s gets the settings of the run', async (mode, { ran }) => {
    const interp = await ran(mode), jit = await ran(mode, { jit: CHILD_ONLY });
    expect(interp.out).toMatch(/child 0\ndone\n$/);
    expect(interp.stats.pagesCompiled).toBe(0);
    expect(jit.stats.workerRefusals).toBe(0);
    expect(jit.stats.workerKeyFailures).toBe(0);
    expect(jit.stats.pagesCompiled, 'the child, which has gone, compiled its loop').toBeGreaterThan(0);
    same(jit, interp);
  });

  test('the default threshold matches an explicit 30000 in a forked process', async ({ ran }) => {
    const explicit = await ran('fork', { jit: { threshold: 30000 } });
    expect(explicit.stats.insns).toBeGreaterThan(0);
    expect(await ran('fork', { jit: {} })).toEqual(explicit);
  });

  test('a compiler failure in a child survives its exit in the session counters', async ({ ran }) => {
    const got = await ran('fork', { jit: CHILD_ONLY, compile(bytes) {
      if (bytes.length > 8) throw new WebAssembly.CompileError('injected');
      return new WebAssembly.Module(bytes as Uint8Array<ArrayBuffer>);
    } });
    same(got, await ran('fork'));
    expect(got.stats.loadFailures).toBeGreaterThan(0);
    expect(got.stats.failureSerial).toBeGreaterThan(0);
    expect(got.stats.workerKeyFailures).toBe(0);
    expect(got.stats).toMatchObject({ lastFailure: 2, insns: 0, codeBytes: 0 });
  });

  test('the session installs grouped exports', async ({ ran }) => {
    let bodies = 0;
    const got = await ran('two', { jit: { threshold: 0, groupPages: true }, compile(bytes) {
      const module = new WebAssembly.Module(bytes as Uint8Array<ArrayBuffer>);
      bodies += WebAssembly.Module.exports(module).length;
      return module;
    } });
    same(got, await ran('two'));
    expect(got.stats.pagesCompiled).toBe(bodies);
    expect(got.stats.pagesCompiled).toBeGreaterThan((await ran('two', { jit: { threshold: 0 } })).stats.pagesCompiled);
  });

  test('the parent alone compiles nothing at that threshold', async ({ begin }) => {
    using s = await begin('fork', { jit: CHILD_ONLY });
    let r;
    // Up to the fork: the run has one process, which has not compiled.
    do r = s.step(1000); while (r.kind === 'yield' && s.memoryReport().processes.length === 1);
    expect(s.jitStats().pagesCompiled).toBe(0);
  });

  test('the pages of a process that has gone are not live', async ({ begin }) => {
    using s = await begin('fork', { jit: CHILD_ONLY });
    let r, seen = 1;
    // Leave room for compiled blocks before the exact finish. Stop when the child has gone.
    do { r = s.step(8192); seen = Math.max(seen, s.memoryReport().processes.length); } while (r.kind === 'yield' && !(seen > 1 && s.memoryReport().processes.length === 1));
    expect(seen).toBeGreaterThan(1);
    const stats = s.jitStats();
    expect(stats.pagesCompiled, 'the child compiled').toBeGreaterThan(0);
    expect({ livePages: stats.livePages, codeBytes: stats.codeBytes }).toEqual({ livePages: 0, codeBytes: 0 });
  });
});

// A second run of the instance of a session, made with the entries the session uses, as a session of its own.
type Inside = Session & { p: number | bigint; m: { _malloc(n: number): number; _free(ptr: number): void; HEAPU8: Uint8Array; _armu_wasm_linux_new(...a: unknown[]): number | bigint; _armu_wasm_linux_exec(...a: unknown[]): number;
  compiled: { imports(): WebAssembly.ModuleImports; slots: { first: number; count: number }; x: { __indirect_function_table: WebAssembly.Table; memory: WebAssembly.Memory; armu_jit_slots(first: number, count: number): number; armu_jit_forget_slots(): void; armu_linux_jit_enable(p: number | bigint, cfg: number | bigint): number }; apply(p: number | bigint, code: CompiledCodeOptions): void } }; host: unknown };

test('loader count, reservation and missing-export rollback', async ({ begin }) => {
  using s = await begin('loop', {});
  const { m, p } = s as Inside, { x, slots } = m.compiled;
  const at = m._malloc(512);
  try {
    x.__indirect_function_table.grow((typeof p === 'bigint' ? 1n : 1) as number);
    x.armu_jit_forget_slots();
    expect(x.armu_jit_slots(slots.first + 1, slots.count)).toBe(0);
    checkJitLoader(m.compiled.imports(), x.__indirect_function_table, slots.first + 1, slots.count, x.memory, typeof p === 'bigint' ? BigInt(at) : at);
  } finally {
    m._free(at);
  }
});

test('Linux reads the same JIT configuration boundaries as core', async ({ begin }) => {
  using s = await begin('loop', {});
  const { m, p } = s as Inside;
  const x = m.compiled.x, cfg = m._malloc(65537);
  try {
    checkJitConfig(x.memory, cfg, () => x.armu_linux_jit_enable(p, typeof p === 'bigint' ? BigInt(cfg) : cfg));
  } finally {
    m._free(cfg);
  }
});

test('two runs of one instance keep their own settings and counters', async ({ begin, jitModules: modules, secondRun }) => {
  const out: string[] = [];
  using a = await begin('loop', { jit: { threshold: 0 } }, modules.jit, out);
  await drive(a);
  const alone = a.jitStats();
  expect(alone.pagesCompiled).toBeGreaterThan(0);
  const first = out.splice(0).join('');
  using b = secondRun(a, 'loop').b;
  await drive(b);
  expect(out.splice(0).join(''), 'the second run prints what the first did').toBe(first);
  expect(b.jitStats().pagesCompiled, 'the second run has the settings of its own, none').toBe(0);
  expect(a.jitStats()).toEqual(alone);
  // A third run compiles, in a child that goes: its counters are its own, and the first run's stay.
  const third = secondRun(a, 'fork');
  using c = third.b;
  (a as Inside).m.compiled.apply(third.p, { jit: CHILD_ONLY });
  await drive(c);
  expect(c.jitStats().pagesCompiled).toBeGreaterThan(0);
  expect(a.jitStats()).toEqual(alone);
  expect(b.jitStats().pagesCompiled).toBe(0);
});

describe('a restore', () => {
  const waitingTest = test
    .extend('waiting', ({ jitModules: modules, jitElf: elf, hostOf }) => async function (code: CompiledCodeOptions, bytes = modules.jit): Promise<Snapshot> {
      using s = await start({ module: bytes, fingerprint: await fingerprint(bytes), elf, argv: ['/app/g', 'wait'], host: hostOf([], new ReadableStream({ start() {} })), memoryBytes: MEMORY, ...code });
      let r;
      do r = s.step(1 << 24); while (r.kind === 'yield');
      expect(r.kind).toBe('wait');
      const snap = s.snapshot();

      return snap;
    })
    .extend('resumed', ({ jitModules: modules, hostOf }) => async function (snap: Snapshot, code: CompiledCodeOptions, bytes = modules.jit): Promise<Ran & { compiledAfter: number }> {
      const out: string[] = [];
      using s = await restore({ module: bytes, fingerprint: await fingerprint(bytes), host: hostOf(out, new TextEncoder().encode('go\n')), snapshot: snap, ...code });
      const before = s.jitStats().pagesCompiled;
      const outcome = await drive(s);
      const stats = s.jitStats();

      return { outcome, out: out.join(''), stats, compiledAfter: stats.pagesCompiled - before };
    });

  waitingTest('takes the settings it is given, off, on and changed', async ({ waiting, ran, resumed }) => {
    const snap = await waiting({ jit: { threshold: 0 }, aotRecord: () => {} });
    const interp = await ran('loop');
    const off = await resumed(snap, {});
    expect(off.compiledAfter, 'off: nothing compiled after the restore').toBe(0);
    const pages: AotPage[] = [];
    const on = await resumed(snap, { jit: { threshold: 0 }, aotRecord: (page) => void pages.push(page) });
    expect(on.compiledAfter, 'on: compiled again').toBeGreaterThan(0);
    expect(pages.length, 'and recorded for the restore that asked').toBeGreaterThan(0);
    const changed = await resumed(snap, { aot: bundleOf(pages) });
    expect(changed.compiledAfter, 'changed: no compiler').toBe(0);
    expect(changed.stats.aotMatches, 'changed: the installed pages ran').toBeGreaterThan(0);
    for (const r of [off, on, changed]) expect(r.out).toBe(interp.out);
  });

  waitingTest('twice leaves the memory of the module as the first did', async ({ recordedPages, waiting, jitModules: modules, hostOf }) => {
    // Many entries, which match no page: what a restore kept of them would show.
    const [real] = packAot(await recordedPages('loop'));
    const keys = Array.from({ length: 512 }, (_, i) => i.toString(16).padStart(16, '0') + 'f'.repeat(16));
    const bundle = [new WebAssembly.Module(withIndex(EMPTY_MODULE, indexOf(real, keys)))];
    const snap = await waiting({});
    const again = async (s0: Snapshot): Promise<Snapshot> => {
      using s = await restore({ module: modules.jit, fingerprint: await fingerprint(modules.jit), host: hostOf([]), snapshot: s0, aot: bundle, jit: { threshold: 0 } });
      const s1 = s.snapshot();

      return s1;
    };
    // The first restore of a snapshot without entries allocates where the next ones free and allocate again: the second and the third are compared.
    const second = await again(await again(snap)), third = await again(second);
    expect(third.memory.length).toBe(second.memory.length);
    let differ = 0;
    for (let i = 0; i < second.memory.length; i++) if (second.memory[i] !== third.memory[i]) differ++;
    // An entry is 24 bytes: the entries of one restore kept into the next would differ by that many times the bundle's pages.
    expect(differ, 'bytes that differ').toBeLessThan(256);
  });
});

describe('where nothing can be compiled', () => {
  const refuse = (): WebAssembly.Module => { throw new Error('this host compiles nothing'); };

  test('installed code runs', async ({ recordedBundle, ran, jitModules: modules }) => {
    const bundle = await recordedBundle('fork');
    const interp = await ran('fork');
    for (const bytes of [modules.jit, modules.aot]) {
      const aot = await ran('fork', { aot: bundle, compile: refuse }, bytes);
      expect(aot.stats.aotMatches).toBeGreaterThan(0);
      same(aot, interp);
    }
  });

  test('the compiler is refused by name', async ({ begin }) => {
    await expect(begin('loop', { jit: {}, compile: refuse })).rejects.toMatchObject({ code: 'ERR_ARMUSER_NO_COMPILE' });
  });

  test('the compiler is refused before the program is loaded', async ({ jitModules: modules, hostOf }) => {
    const bytes = modules.jit;
    await expect(start({ module: bytes, fingerprint: await fingerprint(bytes), elf: new Uint8Array(4), argv: ['/app/g'], host: hostOf([]), memoryBytes: MEMORY, jit: {}, compile: refuse })).rejects.toMatchObject({ code: 'ERR_ARMUSER_NO_COMPILE' });
  });

  test('a module without the feature refuses the options', async ({ begin, jitModules: modules, plainJitBytes: plain }) => {
    await expect(begin('loop', { jit: {} }, modules.aot)).rejects.toMatchObject({ code: 'ERR_ARMUSER_UNIMPL' });
    await expect(begin('loop', { aotRecord: () => {} }, modules.aot)).rejects.toMatchObject({ code: 'ERR_ARMUSER_UNIMPL' });
    await expect(begin('loop', { aot: [] }, plain)).rejects.toMatchObject({ code: 'ERR_ARMUSER_UNIMPL' });
  });
});

test('an installed module that leaves a slot empty is refused, and its page interpreted', async ({ recordedPages, ran, jitModules: modules }) => {
  const [bundle] = packAot(await recordedPages('loop'));
  const empty = [new WebAssembly.Module(withIndex(EMPTY_MODULE, (() => { const v = aotSection(bundle); return new Uint8Array(v.buffer, v.byteOffset, v.byteLength); })()))];
  const interp = await ran('loop'), refused = await ran('loop', { aot: empty }, modules.aot);
  expect(refused.stats.aotMatches).toBeGreaterThan(0);
  expect(refused.stats.pagesRefused).toBeGreaterThan(0);
  same(refused, interp);
});

test('an installed module whose element segment is longer than its index is refused before it fills a slot', async ({ recordedPages, ran, jitModules: modules }) => {
  // Each page with one more page, of a key above every page's, that the index leaves out.
  const overlong = [...new Map((await recordedPages('loop')).map((p) => [p.key, p])).values()].map((p) => {
    const [whole] = packAot([p, { ...p, key: 'f'.repeat(32) }]);
    const v = aotSection(whole), index = new Uint8Array(v.buffer, v.byteOffset, 40 + 4120).slice();
    new DataView(index.buffer).setUint32(4, 1, true);
    return new WebAssembly.Module(withIndex(withoutIndex(whole), index));
  });
  const interp = await ran('loop'), refused = await ran('loop', { aot: overlong }, modules.aot);
  expect(refused.stats.aotMatches).toBeGreaterThan(0);
  expect(refused.stats.aotLoads, 'no module was instantiated').toBe(0);
  expect(refused.stats.pagesRefused).toBeGreaterThan(0);
  same(refused, interp);
});

test('an aotRecord that throws fails the session as a host function that throws does', async ({ begin }) => {
  const boom = new Error('aotRecord failed');
  using s = await begin('loop', { jit: { threshold: 0 }, aotRecord: () => {
    throw boom;
  } });
  await expect(drive(s)).rejects.toBe(boom);
  expect(() => s.step()).toThrow(expect.objectContaining({ code: 'ERR_ARMUSER_STATE' }));
});

test('a page whose words are not those of its record is not entered there', async ({ recordedPages, ran, jitModules: modules }) => {
  // One page to a module; the words of the first record changed, its key kept.
  const bundle = packAot(await recordedPages('loop'), { maxPages: 1 });
  const altered = bundle.slice();
  altered[0] = bundle[0].slice();
  const v = aotSection(altered[0]);
  v.setUint32(40 + 24, v.getUint32(40 + 24, true) ^ 1, true);
  const interp = await ran('loop'), r = await ran('loop', { aot: altered.map((m) => new WebAssembly.Module(m as Uint8Array<ArrayBuffer>)) }, modules.aot);
  expect(r.stats.aotMismatches, 'the page of the altered record was compared and run without its code').toBeGreaterThan(0);
  same(r, interp);
});

describe('the command line', () => {
  const manifestUrl = new URL(import.meta.resolve('@armuser/linux/package.json'));
  const command = fileURLToPath(new URL((JSON.parse(fs.readFileSync(manifestUrl, 'utf8')) as { bin: { armuser: string } }).bin.armuser, manifestUrl));
  const armuserOnTest = test
    .extend('armuserOn', ({ jitFiles: files, runChild }) => async (program: string[], ...args: string[]) => {
      const r = await runChild(process.execPath, [command, '--module', files.jit, ...args, ...program], { allowFailure: true });
      const line = r.stderr.trim().split('\n').at(-1) ?? '';
      return { status: r.status, stdout: r.stdout, stats: line.startsWith('{') ? (JSON.parse(line) as JitStats) : null };
    })
    .extend('armuser', ({ armuserOn, jitFiles: files }) => (...args: string[]): ReturnType<typeof armuserOn> => armuserOn([files.guest, 'fork'], ...args));

  armuserOnTest('--jit default uses the page-entry threshold of 30000', async ({ armuser }) => {
    const explicit = await armuser('--jit', '30000', '--jit-stats');
    expect(explicit.status).toBe(0);
    expect(explicit.stats?.insns).toBeGreaterThan(0);
    expect(await armuser('--jit', 'default', '--jit-stats')).toEqual(explicit);
  });

  armuserOnTest('records a run to a bundle module and runs from it without the compiler', async ({ tempDir: scratch, armuser }) => {
    const file = path.join(scratch, 'recorded.wasm');
    const interp = await armuser('--jit-stats');
    const recording = await armuser('--jit', '0', '--aot-record', file, '--jit-stats');
    expect(WebAssembly.Module.customSections(new WebAssembly.Module(fs.readFileSync(file)), 'armuser.aot').length, 'a bundle module').toBe(1);
    const replay = await armuser('--aot', file, '--jit-stats');
    expect(interp.stdout).toMatch(/done\n$/);
    expect(interp.stats?.pagesCompiled).toBe(0);
    expect(recording.stats?.pagesCompiled).toBeGreaterThan(0);
    expect(replay.stats?.pagesCompiled).toBe(0);
    expect(replay.stats?.aotMatches).toBeGreaterThan(0);
    for (const r of [recording, replay]) expect({ status: r.status, stdout: r.stdout }).toEqual({ status: interp.status, stdout: interp.stdout });
  });

  armuserOnTest('splits what it records by a bound, gathers runs by recording what an earlier bundle lacks, and runs from all the files', async ({ jitFiles: files, armuserOn, tempDir: scratch }) => {
    // A program whose two loops are in two pages of code.
    const pair = [files.guest, 'two'];
    const interp = await armuserOn(pair, '--jit-stats');
    const split = path.join(scratch, 'split.wasm');
    const first = await armuserOn(pair, '--jit', '0', '--aot-max-pages', '1', '--aot-record', split, '--jit-stats');
    const parts = fs.readdirSync(scratch).filter((f) => /^split-\d+\.wasm$/.test(f)).sort().map((f) => path.join(scratch, f));
    expect(parts.length, 'one file per module').toBeGreaterThan(1);
    expect(fs.existsSync(split), 'a numbered file, not the name itself').toBe(false);
    for (const f of parts) expect(readAot(new WebAssembly.Module(fs.readFileSync(f))).pages.length).toBe(1);
    const replay = await armuserOn(pair, ...parts.flatMap((f) => ['--aot', f]), '--jit-stats');
    expect(replay.stats?.pagesCompiled).toBe(0);
    expect(replay.stats?.aotMatches).toBe(first.stats?.pagesCompiled);
    // A run that has the first file records the pages it lacks alone; the two files together run all.
    const rest = path.join(scratch, 'rest.wasm');
    const second = await armuserOn(pair, '--jit', '0', '--aot', parts[0], '--aot-record', rest, '--jit-stats');
    expect(second.stats?.pagesCompiled, 'the pages of the first file are not compiled again').toBeLessThan(first.stats?.pagesCompiled ?? 0);
    const both = await armuserOn(pair, '--aot', parts[0], '--aot', rest, '--jit-stats');
    expect(both.stats?.pagesCompiled).toBe(0);
    expect(both.stats?.aotMatches).toBe(first.stats?.pagesCompiled);
    for (const r of [first, replay, second, both]) expect({ status: r.status, stdout: r.stdout }).toEqual({ status: interp.status, stdout: interp.stdout });
    for (const bound of ['0', 'many']) expect((await armuserOn(pair, '--jit', '0', '--aot-max-pages', bound, '--aot-record', split)).status, `a bound of ${bound}`).toBe(125);
    expect((await armuserOn(pair, '--aot-max-bytes', '9999')).status, 'a bound without --aot-record').toBe(125);
  });

  armuserOnTest('takes a limit of compiled bytes and refuses a threshold that is no number', async ({ armuser, tempDir: scratch }) => {
    const limited = await armuser('--jit', '0', '--jit-max-code-bytes', '1', '--jit-stats');
    expect(limited.stats?.pagesOverBudget).toBeGreaterThan(0);
    expect((await armuser('--jit', 'often')).status).toBe(125);
    expect((await armuser('--jit-max-code-bytes', '1')).status, 'a limit without --jit').toBe(125);
    expect((await armuser('--aot-record', path.join(scratch, 'unused'))).status, 'recording without --jit').toBe(125);
  });

  armuserOnTest('refuses a file that is no bundle module, and a bundle of the other kind by its header', async ({ runChild, otherAotPath: other, tempDir: scratch, jitFiles: files, armuser }) => {
    const empty = path.join(scratch, 'empty.wasm');
    fs.writeFileSync(empty, EMPTY_MODULE);
    const notBundle = await runChild(process.execPath, [command, '--module', files.jit, '--aot', empty, files.guest, 'fork'], { allowFailure: true });
    expect(notBundle.status).toBe(125);
    expect(notBundle.stderr).toMatch(/aot module 0 has no custom section armuser.aot/);
    const dir = path.join(scratch, 'not-a-file');
    fs.mkdirSync(dir);
    expect((await runChild(process.execPath, [command, '--module', files.jit, '--aot', dir, files.guest, 'fork'], { allowFailure: true })).status, 'a directory').toBe(125);
    // A bundle recorded by the module built with or without wasm-float, given to the module of the other kind.
    const file = path.join(scratch, 'own.wasm');
    expect((await armuser('--jit', '0', '--aot-record', file)).status).toBe(0);
    const crossed = await runChild(process.execPath, [command, '--module', other, '--aot', file, files.guest, 'fork'], { allowFailure: true });
    expect(crossed.status).toBe(125);
    expect(crossed.stderr).toMatch(/aot module 0 was made for another build: its wasmFloat is/);
  });
});

// MRS DAIF is refused to a program, interpreted or compiled.
const READS_DAIF = tinyElf([0xd53b4220, movz(0, 0), movz(8, 94), SVC]);

test.for([undefined, { threshold: 0 }])('a system register the kernel refuses is SIGILL with jit %o', async (jit, { jitModules }) => {
  using session = await start({ module: jitModules.jit, elf: READS_DAIF, argv: ['guest'], host: memoryHost(), jit });
  expect(await drive(session)).toMatchObject({ kind: 'signal', signal: 'SIGILL' });
});
