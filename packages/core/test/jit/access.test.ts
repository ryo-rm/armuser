// @module-tag standard-jit
import { createHash } from 'node:crypto';
import { expect } from 'vitest';
import type { AotPage, Core, CoreEvent, Engine } from '@armuser/core';
import { coreTest as test } from '../fixtures.ts';
import { countAccessHelpers, trapAccessHelpers } from '../../../../tests/support/aot.ts';
import { WAYS, core as makeCore, install, installed, words } from './driver.ts';

const CODE = 0x10000, DIRECT = 0x100000, MAPPED = 0x200000, FRAMES = 0x300000, PAGE = 0x1000;
const RW = { read: true, write: true };
type Form = { name: string; word: number; offset: number };
function accessForms(): Form[] {
  const forms: Form[] = [];
  for (const [name, word] of Object.entries({
    ldrb: 0x39400001, strb: 0x39000002, ldrh: 0x79400001, strh: 0x79000002, ldrw: 0xb9400001, strw: 0xb9000002, ldrx: 0xf9400001, strx: 0xf9000002,
    ldrsbx: 0x39800001, ldrsbw: 0x39c00001, ldrshx: 0x79800001, ldrshw: 0x79c00001, ldrsw: 0xb9800001,
    ldrB: 0x3d400001, strB: 0x3d000002, ldrH: 0x7d400001, strH: 0x7d000002, ldrS: 0xbd400001, strS: 0xbd000002,
    ldrD: 0xfd400001, strD: 0xfd000002, ldrQ: 0x3dc00001, strQ: 0x3d800002,
  })) {
    const unscaled = word & ~0x01000000;
    const width = name.endsWith('Q') ? 16 : 1 << (word >>> 30);
    forms.push({ name, word: word | (1 << 10), offset: width },
      { name: name + ' unscaled', word: unscaled | 0x1ff000, offset: -1 },
      { name: name + ' pre', word: unscaled | 0x1ffc00, offset: -1 },
      { name: name + ' post', word: unscaled | 0x1400, offset: 0 });
    if (!(word & (1 << 26))) forms.push({ name: name + ' unprivileged', word: unscaled | 0x1ff800, offset: -1 });
    for (const [extend, option] of Object.entries({ uxtw: 2, lsl: 3, sxtw: 6, sxtx: 7 })) for (const scaled of [0, 1]) {
      forms.push({ name: name + ' ' + extend + (scaled ? ' scaled' : ''), word: unscaled | 0x260800 | (option << 13) | (scaled << 12), offset: scaled ? width : 1 });
    }
  }
  for (const [name, word] of Object.entries({
    ldpw: 0x29400c01, stpw: 0x29001002, ldpx: 0xa9400c01, stpx: 0xa9001002, ldpsw: 0x69400c01,
    ldpS: 0x2d400c01, stpS: 0x2d001002, ldpD: 0x6d400c01, stpD: 0x6d001002, ldpQ: 0xad400c01, stpQ: 0xad001002,
  })) {
    const width = name.endsWith('Q') ? 16 : name.endsWith('x') || name.endsWith('D') ? 8 : 4;
    const imm = word | (1 << 15);
    forms.push({ name, word: imm, offset: width }, { name: name + ' pre', word: imm | 0x800000, offset: width },
      { name: name + ' post', word: imm ^ 0x1800000, offset: 0 });
    if (name !== 'ldpsw') forms.push({ name: name + ' non-temporal', word: imm & ~0x01000000, offset: width });
  }
  for (const [count, op] of [[2, 8], [3, 4], [4, 0]]) for (const load of [0, 1]) for (const q of [0, 1]) {
    for (const size of [0, 1, 2, 3]) {
      if (!q && size === 3) continue;
      const name = (load ? 'ld' : 'st') + count + (q ? 'Q' : 'D') + (8 << size);
      const word = 0x0c000000 | (q << 30) | (load << 22) | (op << 12) | (size << 10) | (load ? 1 : 2);
      forms.push({ name, word, offset: 0 }, { name: name + ' post', word: word | 0x9f0000, offset: 0 },
        { name: name + ' register post', word: word | 0x860000, offset: 0 });
    }
  }
  for (const n of [1, 2, 3, 4]) for (const q of [0, 1]) for (const size of [0, 1, 2, 3]) {
    const post = [0, 0x9f0000, 0x860000][(n + q + size) % 3];
    const base = (q << 30) | post | 31;
    const single = 0x0d000000 | base | (((n - 1) & 1) << 21) | (((n - 1) >> 1) << 13);
    const tag = n + '_' + size + '_' + q;
    forms.push({ name: 'ldR' + tag, word: single | 0x40c000 | (size << 10), offset: 0 });
    for (const load of [0, 1]) {
      const name = (load ? 'ld' : 'st') + tag;
      forms.push({ name: name + ' lane', word: single | (load << 22) | [0x1c00, 0x5800, 0x9000, 0x8400][size], offset: 0 });
      if (size === 0) forms.push({ name: name + ' contiguous', word: 0x0c000000 | base | (load << 22) | ([7, 10, 6, 2][n - 1] << 12), offset: 0 });
    }
  }
  return forms;
}
const forms = accessForms();
const program = Buffer.from(new Uint32Array(forms.flatMap(({ word }, k) => [0x14000001, word, word, 0xd4200000 | (k << 5)])).buffer);
const codeSize = Math.ceil(program.length / PAGE) * PAGE;

// A kind of memory: what it maps besides the code page, and the edges whose neighbourhood the runs access and compare.
type Config = { name: string; setup: (core: Core, e: Engine) => void; edges: number[] };
function pageMap(e: Engine): void {
  e.map(MAPPED - PAGE, PAGE, {});
  e.map(MAPPED, 2 * PAGE, RW);
  e.map(MAPPED + 2 * PAGE, PAGE, { write: true });
  e.map(MAPPED + 3 * PAGE, PAGE, { read: true });
}
const MAP_EDGES = [MAPPED, MAPPED + PAGE, MAPPED + 2 * PAGE, MAPPED + 3 * PAGE, MAPPED + 4 * PAGE];

// What the tests reach below the package's API (engines.test.ts): the exports, the allocator and the address of an engine.
type Raw = { x: Record<string, (...a: unknown[]) => unknown>; memory: WebAssembly.Memory; wide: boolean; malloc(n: number): number; release(p: number): void; big(n: number): number | bigint };
const raw = (core: Core): Raw => core as unknown as Raw;
// A frame region of 4 pages whose last has no frame (armu_mem_map_frames, prot R | W).
function frames(core: Core, e: Engine): void {
  const r = raw(core), width = r.wide ? 8 : 4, table = r.malloc(4 * width);
  for (let k = 0; k < 3; k++) {
    const frame = r.malloc(2 * PAGE), at = Math.ceil(frame / PAGE) * PAGE, dv = new DataView(r.memory.buffer);
    if (r.wide) dv.setBigUint64(table + k * width, BigInt(at), true);
    else dv.setUint32(table + k * width, at, true);
  }
  const rc = r.x.armu_mem_map_frames((e as unknown as { ptr: unknown }).ptr, BigInt(FRAMES), BigInt(4 * PAGE), r.big(table), 3);
  if (rc !== 0) throw new Error(`armu_mem_map_frames: ${String(rc)}`);
}
const CONFIGS: Config[] = [
  { name: 'direct region', setup: (_, e) => e.mapDirect(DIRECT, 3 * PAGE, RW), edges: [DIRECT, DIRECT + PAGE, DIRECT + 3 * PAGE, DIRECT + 2 ** 32] },
  { name: 'write-only direct region', setup: (_, e) => e.mapDirect(DIRECT, 3 * PAGE, { write: true }), edges: [DIRECT, DIRECT + PAGE, DIRECT + 3 * PAGE] },
  { name: 'read-only direct region', setup: (_, e) => e.mapDirect(DIRECT, 3 * PAGE, { read: true }), edges: [DIRECT, DIRECT + PAGE, DIRECT + 3 * PAGE] },
  { name: 'execute-only direct region', setup: (_, e) => e.mapDirect(DIRECT, 3 * PAGE, { execute: true }), edges: [DIRECT, DIRECT + 3 * PAGE] },
  { name: 'direct region at zero', setup: (_, e) => e.mapDirect(0, PAGE, RW), edges: [0, PAGE] },
  { name: 'page map', setup: () => {}, edges: [] },
  { name: 'frame region', setup: frames, edges: [FRAMES + PAGE, FRAMES + 3 * PAGE, FRAMES + 2 ** 32] },
];
// The addresses of the runs around an edge: inside, across it and past it.
const OFFSETS = [-64, -63, -48, -47, -32, -31, -24, -23, -16, -15, -8, -7, -4, -3, -2, -1, 0, 1];

// The bytes around an edge that the host can read: those of the pages on either side that have memory.
function around(e: Engine, edge: number): string {
  const part = (at: number): string => {
    try {
      return Buffer.from(e.read(BigInt(at), 64)).toString('hex');
    } catch {
      return '-';
    }
  };
  return `${part(edge - 64)}|${part(edge)}`;
}
const text = (ev: CoreEvent): string => JSON.stringify(ev, (_, v) => (typeof v === 'bigint' ? v.toString(16) : v));

// Every run of the configuration: its form, address, event, cpu state and the bytes around its edge.
function runAll(core: Core, c: Config): string[] {
  using e = core.newEngine();
  e.map(CODE, codeSize, { read: true, execute: true });
  e.write(CODE, program);
  pageMap(e);
  c.setup(core, e);
  const edges = [...c.edges, ...MAP_EDGES];
  const r = words(edges.length * 4 * PAGE, edges.length);
  edges.forEach((edge, k) => {
    for (const at of [edge - PAGE, edge]) {
      try {
        e.write(BigInt(at), new Uint8Array(r.buffer, k * 4 * PAGE, PAGE));
      } catch {
      }
    }
  });
  const out: string[] = [];
  using cpu = e.newCpu();
  let run = 0;
  for (const edge of edges) for (const off of OFFSETS) forms.forEach(({ name, offset }, k) => {
    run++;
    for (let n = 0; n < 31; n++) cpu.state.setX(n, BigInt(0x1000 * run + n));
    for (let n = 0; n < 6; n++) cpu.state.setV(n, new Uint8Array(new Uint32Array([run, n, ~run, ~n]).buffer));
    cpu.state.setX(0, BigInt(edge + off - offset));
    cpu.state.setX(6, 1n);
    cpu.state.pc = BigInt(CODE + 16 * k);
    const ev = cpu.run();
    out.push(`${name} ${(edge + off).toString(16)} ${text(ev)} ${createHash('sha256').update(cpu.state.save()).update(around(e, edge)).digest('hex')}`);
  });
  return out;
}

test.for(CONFIGS.map((c) => c.name))('%s', async (name, { ways }) => {
  const c = CONFIGS.find((x) => x.name === name) as Config;
  const r = await ways.run((core) => runAll(core, c));
  expect(r.jit0.stats.compiled, 'the compiler compiled the code pages').toBeGreaterThan(0);
  expect(r.aot.stats.aotMatched, 'the installed compiled page ran').toBeGreaterThan(0);
  const want = r.interp.result;
  expect(want.some((l) => l.includes('"fault"') && !l.includes('"brk"')), 'some runs fault').toBe(true);
  for (const way of WAYS) {
    const at = r[way].result.findIndex((l, i) => l !== want[i]);
    expect(at === -1 ? '' : `${r[way].result[at]}\n  interpreted: ${want[at]}`, `${way}: the first run that differs`).toBe('');
  }
});

test.for(['direct', 'frame'])('%s loads and stores run with both access helpers trapped', async (mapping, { module, aotModule }) => {
  const run = (core: Core): number => {
    using e = core.newEngine();
    e.map(CODE, codeSize, { read: true, execute: true });
    e.write(CODE, program);
    if (mapping === 'frame') frames(core, e);
    else e.mapDirect(DIRECT, PAGE, RW);
    using cpu = e.newCpu();
    forms.forEach(({ name }, k) => {
      cpu.state.pc = BigInt(CODE + 16 * k);
      cpu.state.setX(0, BigInt((mapping === 'frame' ? FRAMES : DIRECT) + 128));
      cpu.state.setX(6, 1n);
      expect(cpu.run(), name).toMatchObject({ kind: 'fault', fault: 'brk' });
    });
    return e.jitStats().aotMatches;
  };
  const pages: AotPage[] = [];
  run(await makeCore(module, 0, pages));
  expect(run(await installed(install(pages.map((p) => ({ ...p, code: trapAccessHelpers(p.code) }))), aotModule))).toBeGreaterThan(0);
});

test.for(['direct', 'mapped'])('every store over compiled %s code agrees with the interpreter before and after invalidation', async (mapping, { module, oracleModule }) => {
  const run = (core: Core): string[] => {
    using e = core.newEngine();
    e.map(CODE, codeSize, { read: true, execute: true });
    e.write(CODE, program);
    const rwx = { ...RW, execute: true };
    if (mapping === 'direct') e.mapDirect(DIRECT, PAGE, rwx);
    else e.map(DIRECT, PAGE, rwx);
    using cpu = e.newCpu();
    const out: string[] = [];
    const at = (pc: number): string => { cpu.state.pc = BigInt(pc); return text(cpu.run()); };
    const target = DIRECT + 16;
    const victim = new Uint8Array(new Uint32Array([0x14000004, 0, 0, 0, 0xd28000e0, 0x1400003b]).buffer);
    e.write(DIRECT + 256, new Uint8Array(new Uint32Array([0xd4200000]).buffer));
    const executeVictim = (): string => {
      cpu.state.setX(0, 99n);
      return at(DIRECT) + ' ' + String(cpu.state.x(0));
    };
    forms.forEach(({ name, offset }, k) => {
      if (!name.startsWith('st')) return;
      e.write(DIRECT, victim);
      const original = executeVictim();
      cpu.state.setX(0, BigInt(target - offset));
      cpu.state.setX(6, 1n);
      const store = at(CODE + 16 * k);
      const beforeFlush = executeVictim();
      e.codeInvalidate(target, 4);
      const afterFlush = executeVictim();
      expect(afterFlush, name).not.toBe(original);
      expect(beforeFlush, name).toBe(mapping === 'direct' ? original : afterFlush);
      out.push(`${name} ${store} ${beforeFlush} ${afterFlush}`);
    });
    return out;
  };
  expect(run(await makeCore(module, 0))).toEqual(run(await makeCore(oracleModule, null)));
});

test('recorded code reuses both mapped translations beside a frame region', async ({ module, aotModule }) => {
  const pages: AotPage[] = [];
  const run = (core: Core, aot?: WebAssembly.Module[]): number => {
    using e = core.newEngine({ aot });
    frames(core, e);
    e.map(CODE, PAGE, { read: true, execute: true });
    e.map(MAPPED, PAGE, RW);
    // Prime both tables, then copy the first word to the next through the remembered page.
    e.write(CODE, new Uint8Array(new Uint32Array([0x14000001, 0xf9000002, 0xf9400001, 0xf9000401, 0xf9400403, 0xd4200000]).buffer));
    using cpu = e.newCpu();
    cpu.state.setX(0, MAPPED);
    cpu.state.setX(2, 37);
    cpu.state.pc = BigInt(CODE);
    expect(cpu.run()).toMatchObject({ fault: 'brk' });
    expect(cpu.state.x(3)).toBe(37n);
    return e.jitStats().aotMatches;
  };
  run(await makeCore(module, 0, pages));
  const core = await makeCore(aotModule, null);
  const r = raw(core), counter = r.malloc(4);
  try {
    new DataView(r.memory.buffer).setUint32(counter, 0, true);
    const aot = install(pages.map((p) => ({ ...p, code: countAccessHelpers(p.code, counter, r.wide) })));
    expect(run(core, aot)).toBeGreaterThan(0);
    expect(new DataView(r.memory.buffer).getUint32(counter, true)).toBe(2);
  } finally {
    r.release(counter);
  }
});

test.for(['frames', 'page map'])('load and store sites keep colliding mappings on %s', async (mapping, { module, aotModule }) => {
  const pages: AotPage[] = [];
  const run = (core: Core, aot?: WebAssembly.Module[]): number => {
    using e = core.newEngine({ aot });
    if (mapping === 'frames') frames(core, e);
    const other = MAPPED + 64 * PAGE;
    e.map(CODE, PAGE, { read: true, execute: true });
    e.map(MAPPED, PAGE, RW);
    e.map(other, PAGE, RW);
    e.write(MAPPED, Uint8Array.of(17));
    e.write(other, Uint8Array.of(93));
    // b next, ldr x1,[x0], str x1,[x3,#8], ldr x2,[x3], str x2,[x0,#8], subs x4,x4,#1, b.ne loop, brk
    e.write(CODE, new Uint8Array(new Uint32Array([0x14000001, 0xf9400001, 0xf9000461, 0xf9400062, 0xf9000402, 0xf1000484, 0x54ffff61, 0xd4200000]).buffer));
    using cpu = e.newCpu();
    cpu.state.setX(0, MAPPED);
    cpu.state.setX(3, other);
    cpu.state.setX(4, 8);
    cpu.state.pc = BigInt(CODE);
    expect(cpu.run()).toMatchObject({ fault: 'brk' });
    expect(cpu.state.x(4)).toBe(0n);
    expect(e.read(MAPPED + 8, 1)[0]).toBe(93);
    expect(e.read(other + 8, 1)[0]).toBe(17);
    return e.jitStats().aotMatches;
  };
  run(await makeCore(module, 0, pages));
  const core = await makeCore(aotModule, null);
  const r = raw(core), counter = r.malloc(4);
  try {
    new DataView(r.memory.buffer).setUint32(counter, 0, true);
    const aot = install(pages.map((p) => ({ ...p, code: countAccessHelpers(p.code, counter, r.wide) })));
    expect(run(core, aot)).toBeGreaterThan(0);
    expect(new DataView(r.memory.buffer).getUint32(counter, true)).toBe(4);
  } finally {
    r.release(counter);
  }
});

test.for(['load', 'store'])('a cached %s faults after its mapping or permission goes away', async (op, { ways }) => {
  const runs = await ways.run((core) => {
    using e = core.newEngine();
    e.map(CODE, PAGE, { read: true, execute: true });
    e.map(MAPPED, PAGE, RW);
    // Prime the remembered page at the first site and retry only the second after invalidation.
    const word = op === 'load' ? 0xf9400001 : 0xf9000001;
    e.write(CODE, new Uint8Array(new Uint32Array([0x14000001, word, 0x14000001, word, 0xd4200000]).buffer));
    using cpu = e.newCpu();
    cpu.state.setX(0, MAPPED);
    cpu.state.setX(1, 17);
    cpu.state.pc = BigInt(CODE);
    expect(cpu.run()).toMatchObject({ fault: 'brk' });
    if (op === 'load') e.unmap(MAPPED, PAGE);
    else e.protect(MAPPED, PAGE, { read: true });
    cpu.state.setX(1, 93);
    cpu.state.pc = BigInt(CODE + 8);
    const fault = cpu.run();
    expect(fault).toMatchObject({ kind: 'fault', fault: op === 'load' ? 'read' : 'write', protection: op === 'store', addr: BigInt(MAPPED), size: 8 });
    if (op === 'store') expect(e.read(MAPPED, 1)[0]).toBe(17);
    return [fault, cpu.state.pc, cpu.state.x(1)];
  });
  expect(runs.jit0.stats.compiled).toBeGreaterThan(0);
  expect(runs.aot.stats.aotMatched).toBeGreaterThan(0);
  for (const way of WAYS) expect(runs[way].result, way).toEqual(runs.interp.result);
});

test('a remembered store beside a frame region checks the whole address, permissions and newly decoded code', async ({ ways }) => {
  const runs = await ways.run((core) => {
    using e = core.newEngine();
    frames(core, e);
    e.map(CODE, PAGE, { read: true, execute: true });
    e.map(MAPPED, PAGE, { ...RW, execute: true });
    // b next, str x2, [x0], brk
    e.write(CODE, new Uint8Array(new Uint32Array([0x14000001, 0xf9000002, 0xd4200000]).buffer));
    using cpu = e.newCpu();
    const store = (addr: number, value: bigint): CoreEvent => {
      cpu.state.setX(0, addr);
      cpu.state.setX(2, value);
      cpu.state.pc = BigInt(CODE);
      return cpu.run();
    };
    const execute = (): bigint => {
      cpu.state.pc = BigInt(MAPPED);
      expect(cpu.run()).toMatchObject({ fault: 'brk' });
      return cpu.state.x(1);
    };
    // Prime the write entry before the first fetch of mov x1, #7 followed by brk.
    expect(store(MAPPED, 0xd4200000d28000e1n)).toMatchObject({ fault: 'brk' });
    expect(execute()).toBe(7n);
    expect(store(MAPPED, 0xd4200000d2800121n)).toMatchObject({ fault: 'brk' });
    expect(execute()).toBe(9n);

    const data = MAPPED + PAGE;
    e.map(data, PAGE, RW);
    expect(store(data + PAGE - 8, 1n)).toMatchObject({ fault: 'brk' });
    const crossing = store(data + PAGE - 4, 2n);
    const alias = store(data + 2 ** 32, 3n);
    e.protect(data, PAGE, { read: true });
    const denied = store(data, 4n);
    const bytes = e.read(data + PAGE - 8, 8);
    e.unmap(data, PAGE);
    const absent = store(data, 5n);
    for (const ev of [crossing, alias, absent]) expect(ev).toMatchObject({ fault: 'write', protection: false });
    expect(denied).toMatchObject({ fault: 'write', protection: true });
    return { crossing, alias, denied, bytes, absent };
  });
  expect(runs.aot.stats.aotMatched).toBeGreaterThan(0);
  for (const way of WAYS) expect(runs[way].result, way).toEqual(runs.interp.result);
});

test.for(['frames', 'page map'])('short call crossing a page on %s', (mapping, { core }) => {
  using e = core.newEngine();
  if (mapping === 'frames') frames(core, e);
  else e.map(FRAMES, PAGE * 3, RW);
  e.map(CODE, 2 * PAGE, { ...RW, execute: true });
  const code = (a: number[]): Uint8Array => new Uint8Array(new Uint32Array(a).buffer);
  e.write(CODE, code([0x94000400, 0xd4200000])); // bl leaf; brk
  e.write(CODE + PAGE, code([0xf9400020, 0xd65f03c0])); // ldr x0, [x1]; ret
  const edge = FRAMES + PAGE - 4;
  e.write(edge, code([17, 23]));
  using cpu = e.newCpu();
  const run = (addr: number): bigint => {
    cpu.state.pc = BigInt(CODE);
    cpu.state.setX(1, addr);
    expect(cpu.run()).toMatchObject({ kind: 'fault', fault: 'brk' });
    return cpu.state.x(0);
  };
  run(FRAMES);
  e.jitEnable({ threshold: 0 });
  expect(run(FRAMES)).toBe(0n);
  expect(e.jitStats()).toMatchObject({ links: 0, insns: 3, pagesCompiled: 1 });
  expect(run(edge)).toBe(0x1700000011n);
  expect(e.jitStats().pagesCompiled).toBe(2);
  const before = e.jitStats();
  expect(run(edge)).toBe(0x1700000011n);
  expect(e.jitStats().links - before.links).toBe(2);
  expect(e.jitStats().insns - before.insns).toBe(3);
});

test('consecutive vector transfers stop at the first fault with only prior writebacks', async ({ ways }) => {
  const edge = DIRECT + PAGE;
  const transfers = [
    [0x4c9f7801, 16, 0], // st1 {v1.4s}, [x0], #16
    ...[4, 8, 16].flatMap((size, i) => {
      const single = [0xbd000001, 0xfd000001, 0x3d800001][i];
      const pair = 0x2d000801 | (i << 30);
      return [
        [single, size, 1 << 10], [pair, size * 2, 2 << 15], // contiguous offsets
        [(single & ~0x01000000) | (size << 12) | 0x400, size, 0], // post-index
        [pair ^ 0x01810000, size * 2, 0],
      ];
    }),
  ];
  for (const [store, size, stride] of transfers) for (const word of [store, store | 0x400000]) {
    const ops = Array.from({ length: 4 }, (_, j) => word + j * stride);
    const program = Buffer.from(new Uint32Array([...ops, 0xd4200000]).buffer);
    const r = await ways.run((c) => {
      using e = c.newEngine();
      e.map(CODE, PAGE, { read: true, execute: true });
      e.write(CODE, program);
      e.mapDirect(DIRECT, PAGE, RW);
      e.map(edge, PAGE, {});
      using cpu = e.newCpu();
      return [4 * size, 3 * size, 2 * size - 1, size, 0].map((left) => {
        e.write(edge - 128, new Uint8Array(words(32, left).buffer));
        for (const v of [1, 2]) cpu.state.setV(v, new Uint8Array(16).fill(v));
        cpu.state.setX(0, edge - left);
        cpu.state.pc = BigInt(CODE);
        const event = cpu.run();
        expect(event).toMatchObject(left === 4 * size ? { fault: 'brk' } : { fault: word & 0x400000 ? 'read' : 'write', protection: true });
        return { event, state: Buffer.from(cpu.state.save()), data: Buffer.from(e.read(edge - 128, 128)) };
      });
    });
    expect(r.jit0.stats.compiled).toBeGreaterThan(0);
    expect(r.aot.stats.aotMatched).toBeGreaterThan(0);
    for (const way of WAYS) expect(r[way].result, way).toEqual(r.interp.result);
  }
});
