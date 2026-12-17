import { createRequire } from 'node:module';
import { expect, inject, vi } from 'vitest';
import { packAot, type AotPage, type Core, type EngineOptions } from '@armuser/core';
import { aotSection, install, withIndex, withoutIndex } from '../../../../tests/support/aot.ts';
import { test as base } from '../../../../tests/support/fixtures.ts';
import { words, RWX } from '../module.ts';

const EMPTY = new Uint8Array([0, 0x61, 0x73, 0x6d, 1, 0, 0, 0]);
const SLOTS = 8;
type Index = number | bigint;
interface Table {
  length: Index;
  get(index: Index): ((n: number) => number) | null;
  set(index: Index, fn: ReturnType<Table['get']>): void;
  grow(count: Index, fn: ReturnType<Table['get']>): Index;
}
interface Program {
  callMain(args: string[]): void;
  wasmTable: Table;
  addFunction(fn: (x: number) => number, signature: string): Index;
  armuserAot?: WebAssembly.Module[];
}
interface Settings {
  armuserJitSlots?: number;
  armuserAot?: WebAssembly.Module[];
  armuserAotOther?: WebAssembly.Module[];
}
interface RunOptions extends Settings {
  afterStart?: WebAssembly.Module[];
  prepare?(program: Program, first: number, end: number): string[] | void;
  record?(program: Program): void;
}
type Factory = (options: Settings & {
  print(line: string): void;
  printErr(line: string): void;
  armuserAotRecord(page: AotPage): void;
}) => Promise<Program>;

const test = base
  .extend('consumer', { scope: 'worker' }, () => inject('consumer'))
  .extend('run', ({ consumer }) => {
    const { default: create } = createRequire(import.meta.url)(consumer.program) as { default: Factory };
    return async (mode: string, { afterStart, prepare, record, ...settings }: RunOptions = {}) => {
      const lines: string[] = [], pages: AotPage[] = [];
      const count = settings.armuserJitSlots ?? SLOTS;
      const program = await create({
        ...settings, armuserJitSlots: count,
        print: line => lines.push(line), printErr: line => lines.push('stderr: ' + line),
        armuserAotRecord(page) { pages.push(page); record?.(program); },
      });
      if (afterStart) program.armuserAot = afterStart;
      const end = Number(program.wasmTable.length);
      const first = end - count;
      expect(first).toBeGreaterThan(4096);
      const args = prepare?.(program, first, end) ?? [];
      program.callMain([mode, ...args]);
      expect(lines, mode).not.toContainEqual(expect.stringMatching(/^FAIL/));
      expect(lines, mode).toContainEqual(expect.stringMatching(/^ok/));
      if (!prepare) {
        for (let i = first; i < end; i++) expect(slot(program.wasmTable, i), `released slot ${i}`).toBeNull();
      }
      return { lines, pages, program, end };
    };
  });

// A memory64 table takes bigint indices, including for grow.
function index(table: Table, value: number): Index {
  return typeof table.length === 'bigint' ? BigInt(value) : value;
}
function slot(table: Table, k: number) { return table.get(index(table, k)); }

function guest(lines: string[]): number[] {
  const line = lines.find(s => s.startsWith('guest '));
  expect(line).toBeDefined();
  return line!.slice(6).split(' ').map(w => Number.parseInt(w, 16));
}
function counters(lines: string[]): Record<string, number> {
  const line = lines.find(s => s.startsWith('stats '));
  expect(line).toBeDefined();
  return JSON.parse(line!.slice(6));
}

function scenario(core: Core, guest: number[], options: EngineOptions) {
  const lo = 0x100000n, size = 0x10000, callee = lo + 0x1000n, far = 0x4000000000n;
  const add = (imm: number) => (0x91000000 | (imm << 10)) >>> 0;
  function execute(fresh: boolean) {
    using engine = core.newEngine(options);
    engine.mapDirect(lo, size, RWX);
    engine.write(lo, words(...guest));
    engine.write(callee, words(add(3), 0xd65f03c0));
    using cpu = engine.newCpu();
    function step(pc: bigint, target: bigint, word = 0) {
      cpu.state.pc = pc;
      cpu.state.setX(20, lo + 0x8000n);
      cpu.state.setX(21, target);
      cpu.state.setX(6, word);
      expect(cpu.run().kind).toBe('syscall');
    }
    step(lo, callee);
    if (!fresh) {
      step(lo + 0x40n, callee, add(5));
      engine.write(callee, words(add(7)));
      step(lo, callee);
      for (const imm of [9, 11]) {
        engine.map(far, 4096, { read: true, execute: true });
        engine.write(far, words(add(imm), 0xd65f03c0));
        step(lo, far);
        engine.unmap(far, 4096);
      }
      for (let i = 0; i < 8; i++) {
        engine.codeInvalidate(lo, size);
        step(lo, callee);
      }
    }
    return engine.jitStats();
  }
  const stats = execute(false);
  execute(true);
  return stats;
}

test('the C consumer records and installs the same code as the core host', async ({ consumer, run, core }) => {
  let instructions: number[], pages: AotPage[];
  if (consumer.kind === 'jit') {
    const steps: WebAssembly.ImportValue[] = [];
    const Instance = WebAssembly.Instance;
    using spy = vi.spyOn(WebAssembly, 'Instance').mockImplementation(class extends Instance {
      constructor(module: WebAssembly.Module, imports?: WebAssembly.Imports) {
        super(module, imports);
        if (imports?.env?.tab) steps.push(imports.env.step);
      }
    });
    let added: number | undefined;
    const jit = await run('jit', { record(program) { added ??= Number(program.addFunction(x => x + 1, 'ii')); } });
    expect(added).toBeDefined();
    expect(added!).toBeGreaterThanOrEqual(jit.end);
    expect(slot(jit.program.wasmTable, added!)?.(41)).toBe(42);
    expect(steps.length).toBeGreaterThan(0);
    for (const step of steps) expect(Function.prototype.toString.call(step)).toMatch(/\[native code\]/);

    instructions = guest(jit.lines);
    const stats = counters(jit.lines);
    expect(stats.pagesCompiled).toBeGreaterThan(SLOTS);
    pages = jit.pages;
    expect(pages.length).toBeGreaterThan(0);
    const recorded: AotPage[] = [];
    expect(scenario(core, instructions, { jit: { threshold: 0 }, aotRecord: p => recorded.push(p) })).toMatchObject(stats);
    const code = (list: AotPage[]) => new Map(list.map(p => [p.key, Buffer.from(p.code).toString('hex')]));
    expect(code(recorded)).toEqual(code(pages));

    const thrown = await run('jit', { record() { throw new Error('the recorder failed'); } });
    expect(thrown.lines).toContainEqual(expect.stringMatching(/^stderr: .*Module\.armuserAotRecord.*the recorder failed/));
    expect(counters(thrown.lines)).toEqual(stats);
  } else {
    instructions = guest((await run('words')).lines);
    pages = [];
    scenario(core, instructions, { jit: { threshold: 0 }, aotRecord: p => pages.push(p) });
  }

  const bundles = install(pages, 1);
  expect(bundles.length).toBeGreaterThan(1);
  const before = counters((await run('aot', { armuserAot: bundles })).lines);
  expect(counters((await run('aot', { afterStart: bundles })).lines)).toEqual(before);
  expect(scenario(core, instructions, { aot: bundles })).toMatchObject(before);

  let first = 0;
  const custom = await run('norange', { armuserJitSlots: 0, armuserAot: bundles, prepare({ wasmTable }) {
    wasmTable.grow(index(wasmTable, 100), slot(wasmTable, 1));
    first = Number(wasmTable.grow(index(wasmTable, SLOTS), null));
    return [String(first), String(SLOTS)];
  } });
  for (let k = first; k < first + SLOTS; k++) expect(slot(custom.program.wasmTable, k)).toBeNull();
  await run('again', { armuserAot: bundles });

  const tampered = packAot(pages, { maxPages: 1 }).map(bytes => {
    bytes[bytes.length - 1] ^= 0xff;
    return new WebAssembly.Module(bytes as Uint8Array<ArrayBuffer>);
  });
  await run('tampered', { armuserAot: tampered });
  await run('pending', { armuserAot: bundles, armuserAotOther: tampered });

  const hollow = bundles.map(m => new WebAssembly.Module(withIndex(EMPTY, new Uint8Array(WebAssembly.Module.customSections(m, 'armuser.aot')[0]))));
  await run('hollow', { armuserAot: hollow });
  const overlong = [...new Map(pages.map(p => [p.key, p])).values()].map(page => {
    const [bundle] = packAot([page, { ...page, key: 'f'.repeat(32) }]);
    const section = aotSection(bundle);
    const short = new Uint8Array(section.buffer, section.byteOffset, 40 + 4120).slice();
    new DataView(short.buffer).setUint32(4, 1, true);
    return new WebAssembly.Module(withIndex(withoutIndex(bundle), short));
  });
  await run('hollow', { armuserAot: overlong });
});

test.skipIf(inject('consumer').kind !== 'jit')('occupied slots stay intact and a single slot limits compilation', async ({ run }) => {
  let own: ReturnType<Table['get']> = null;
  const occupied: number[] = [];
  const { program } = await run('crowded', { prepare({ wasmTable }, first, end) {
    own = slot(wasmTable, 1);
    expect(own).not.toBeNull();
    for (let k = first; k < end; k++) {
      wasmTable.set(index(wasmTable, k), own);
      occupied.push(k);
    }
  } });
  for (const k of occupied) expect(slot(program.wasmTable, k)).toBe(own);
  await run('full', { armuserJitSlots: 1 });
});

test('the refusal of a module without a bundle index names the module', async ({ run }) => {
  const { lines } = await run('refuse', { armuserAot: [new WebAssembly.Module(EMPTY)] });
  expect(lines).toContainEqual(expect.stringContaining('Module.armuserAot[0]'));
});
