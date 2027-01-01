// @module-tag standard-jit
import { expect, inject } from 'vitest';
import { loadCore, type Core, type Engine } from '@armuser/core';
import { core, countSteps, firstDiff, runLoop, words } from './driver.ts';
import { coreTest as test } from '../fixtures.ts';

const CODE = 0x40000, DATA = CODE + 0x8000;
const cases: Record<string, number[]> = {};
for (const sf of [0, 1]) for (const signed of [0, 1]) {
  cases[(signed ? 'sdiv' : 'udiv') + (sf ? ' X' : ' W')] = [0x1ac20821 | (sf << 31) | (signed << 10)];
}
for (const [name, word] of Object.entries({
  'adc W': 0x1a020021, 'adc X': 0x9a020021, 'umulh X': 0x9bc27c21,
  'fmov top to X': 0x9eae0021, 'fmov X to top': 0x9eaf0021, 'fcsel': 0x1e220c21, 'fabs': 0x1e20c021, 'fneg': 0x1e614021,
  'fmov W,S': 0x1e260021, 'fmov S,W': 0x1e270021, 'fmov X,D': 0x9e660021, 'fmov D,X': 0x9e670021,
  'mov X,V.D[1]': 0x4e183c21, 'mov W,V.B[7]': 0x0e0f3c21, 'mov W,V.H[3]': 0x0e0e3c21, 'mov W,V.S[2]': 0x0e143c21,
  'add D': 0x5ee28421, 'dup 8B': 0x0e010c21, 'dup 16B': 0x4e010c21, 'dup 8H': 0x4e020c21,
  'dup 4S': 0x4e040c21, 'dup 2D': 0x4e080c21,
})) cases[name] = [word];
for (const [name, word] of Object.entries({ W: 0x18000001, X: 0x58000001, SW: 0x98000001, S: 0x1c000001, D: 0x5c000001, Q: 0x9c000001 })) {
  cases['literal ' + name] = [word | (((DATA - CODE - 4) / 4) << 5)];
}
cases['mapped contiguous'] = [0x4c40201e, 0x4c00201e];
cases['mapped lane'] = [0x4d409001, 0x4d009001];
cases['mapped replicate'] = [0x4d40c801];
cases['mapped load and store'] = [0xf9400001, 0xf9000401];
for (const size of [0, 1, 2, 3]) {
  const width = size << 30;
  cases['acquire ' + size] = [width | 0x08dffc01];
  cases['release ' + size] = [width | 0x089ffc01];
  cases['exclusive pair ' + size] = [width | 0x085ffc02, width | 0x0803fc01, width | 0x0804fc02];
}

for (const [name, word] of Object.entries({
  'fmov W,H': 0x1ee60021, 'fmov H,W': 0x1ee70021, 'fmov X,H': 0x9ee60021, 'fmov H,X': 0x9ee70021,
  wfet: 0xd5031000, wfit: 0xd5031020,
  'dmb ish': 0xd5033bbf, 'dsb ish': 0xd5033b9f, 'isb': 0xd5033fdf,
  'mapped ld1 pair post': 0x4cdfa801, 'mapped st1 pair post': 0x4c9fa801,
  'mapped ld1 lane post': 0x4dc28401, 'mapped st1 lane post': 0x4d828401,
  'mapped ld1 register post': 0x4cc27801, 'mapped st1 register post': 0x4c827801,
})) cases[name] = [word];
for (const size of [0, 1, 2, 3]) {
  const width = size << 30;
  const lane = (1 << size) | 16;
  cases['dup element ' + size] = [0x4e000421 | (lane << 16)];
  cases['mov scalar ' + size] = [0x5e000421 | (lane << 16)];
  cases['ins element ' + size] = [0x6e000421 | (lane << 16)];
  cases['ins general ' + size] = [0x4e001c21 | (lane << 16)];
  cases['mapped ldapr ' + size] = [width | 0x38bfc001];
  cases['mapped ldlar ' + size] = [width | 0x08df7c01];
  cases['mapped stllr ' + size] = [width | 0x089f7c01];
  cases['mapped cas ' + size] = [width | 0x08a17c02];
  cases['exclusive clear ' + size] = [width | 0x085f7c02, 0xd5033f5f, width | 0x08037c01];
  cases['exclusive relaxed ' + size] = [width | 0x085f7c02, width | 0x08037c01];
  for (let op = 0; op <= 8; op++) cases['mapped rmw ' + op + ' size ' + size] = [width | 0x38210002 | (op << 12)];
}

const vectorCases: Record<string, number> = {};
for (const [name, word] of Object.entries({
  'fmov 4H': 0x0f02fc21, 'fmov 8H': 0x4f02fc21,
  'eor3': 0xce020c21, 'bcax': 0xce220c21, 'rax1': 0xce628c21, 'xar': 0xce820c21,
  'mla element': 0x6f720821, 'mls element': 0x6fa24821, 'mul element': 0x4f728821,
  'smlal element': 0x0f722821, 'umlsl element': 0x6fa26821, 'smull element': 0x4f72a821,
  'fmov S': 0x1e204021, 'fmov D': 0x1e604021, 'fmov H': 0x1ee04021, 'fmov H immediate': 0x1ee21001, 'fcsel H': 0x1ee20c21,
  'fabs H': 0x1ee0c021, 'fneg H': 0x1ee14021, 'addp D': 0x5ef1b821, 'addp 2D': 0x4ee2bc21,
  'mov element D': 0x6e180421, 'smov W,B': 0x0e032c21, 'smov W,H': 0x0e062c21, 'smov X,B': 0x4e032c21, 'smov X,H': 0x4e062c21, 'smov X,S': 0x4e0c2c21,
  'orr immediate': 0x4f021421, 'bic immediate': 0x2f021421, 'sshr full': 0x4f080421, 'ushr full': 0x6f100421,
  'ssra': 0x4f221421, 'usra': 0x6f221421, 'shl': 0x4f225421, 'mul': 0x4e629c21, 'mla': 0x4ea29421, 'mls': 0x6ea29421,
  'cmhi D': 0x7ee23421, 'cmhs 2D': 0x6ee23c21, 'cmtst': 0x4ea28c21, 'cmeq': 0x6ea28c21, 'cmgt': 0x4ea23421,
  'cmge': 0x4ea23c21, 'cmle zero': 0x6ea09821, 'cmlt zero': 0x4ea0a821, 'abs': 0x4ea0b821, 'neg': 0x6ee0b821,
})) vectorCases[name] = word;
for (const q of [0, 1]) {
  for (const [name, word] of Object.entries({ ext: 0x2e023821, cnt: 0x0e205821, not: 0x2e205821, rbit: 0x2e605821, fabsH: 0x0ef8f821, fnegH: 0x2ef8f821 }))
    vectorCases[name + q] = word | (q << 30);
  for (const size of [0, 1, 2]) {
    const bits = (q << 30) | (size << 22);
    for (const [name, word] of Object.entries({
      xtn: 0x0e212821, sminp: 0x0e22ac21, uminp: 0x2e22ac21, smaxp: 0x0e22a421, umaxp: 0x2e22a421, addp: 0x0e22bc21,
      smin: 0x0e226c21, umin: 0x2e226c21, smax: 0x0e226421, umax: 0x2e226421, add: 0x0e228421, sub: 0x2e228421,
    })) vectorCases[name + q + size] = word | bits;
    vectorCases['shll' + q + size] = 0x2e213821 | bits;
    const width = 8 << size;
    for (const shift of [1, width]) {
      vectorCases[`shrn ${q} ${width} ${shift}`] = 0x0f008421 | (q << 30) | ((2 * width - shift) << 16);
    }
    for (const u of [0, 1]) {
      const id = [u, q, size].join('');
      vectorCases['shift long' + id] = 0x0f01a421 | (8 << (16 + size)) | (u << 29) | (q << 30);
      for (const op of [0, 1, 2, 3, 5, 7, 8, 10, 12])
        vectorCases['wide ' + op + ' ' + id] = 0x0e220021 | (op << 12) | (u << 29) | bits;
    }
  }
}
for (const bits of [0, 0x40000000, 0x40400000]) {
  cases['fabs vector ' + bits] = [0x0ea0f821 | bits];
  cases['fneg vector ' + bits] = [0x2ea0f821 | bits];
}

for (const [name, word] of Object.entries(vectorCases)) cases[name] = [word];

test('integer vector records agree with the interpreter', async ({ module, oracleModule, jit }) => {
  const compiled = await core(module, 0), oracle = await core(oracleModule, null);
  const forms = Object.entries(vectorCases);
  const n = 32768;
  for (let k = 0; k < forms.length; k += 8) {
    const group = forms.slice(k, k + 8);
    const loop = [0x3dc00402, 0x3dc00803];
    for (const [name, word] of group) {
      loop.push(0x3dc00001, name.startsWith('smov') ? (word & ~31) | 6 : word, 0x3d800021, 0xf9000826, 0x91008021);
    }
    loop.push(0x9100c000, 0xf1000442);
    loop.push(0x54000001 | ((-loop.length & 0x7ffff) << 5), 0xd4200000);
    const code = Buffer.from(new Uint32Array(loop).buffer);
    for (let j = 0; j < 16 * jit.soak; j++) {
      const input = new Uint8Array(words(n * 12, 16 * k + j).buffer);
      const run = (c: Core) => runLoop(c, code, input, n, n * group.length * 32);
      const want = run(oracle), got = run(compiled);
      const diff = firstDiff(want.out, got.out, 32);
      expect(diff, group[diff % group.length]?.[0]).toBe(-1);
      expect(got.state.equals(want.state)).toBe(true);
    }
  }
});

function exercise(e: Engine, ops: number[], mapping: 'aligned' | 'unaligned' | 'crossing' | 'absent') {
  e.map(CODE, 4096, { read: true, execute: true });
  if (mapping !== 'absent') e.map(DATA, 4096, { read: true, write: true });
  const code = new Uint32Array([0x14000001, ...ops, 0xd4200000]);
  e.write(CODE, new Uint8Array(code.buffer));
  using cpu = e.newCpu();
  const values = [0n, 1n, -1n, 1n << 31n, 1n << 63n, 0x80000000ffffffffn, 0x7ff0000000000001n];
  const results = [];
  for (const a of values) for (const b of values) {
    const bytes = new Uint8Array(new BigUint64Array([BigInt.asUintN(64, a), BigInt.asUintN(64, ~b)]).buffer);
    if (mapping !== 'absent') e.write(DATA, bytes);
    cpu.state.pc = BigInt(CODE);
    cpu.state.pstate = 0xb0000000; cpu.state.fpsr = 0x08000010; cpu.state.fpcr = 0x01000000;
    cpu.state.setX(0, DATA + (mapping === 'crossing' ? 4095 : mapping === 'unaligned' ? 1 : 0));
    cpu.state.setX(1, a); cpu.state.setX(2, b);
    cpu.state.setV(1, bytes); cpu.state.setV(2, bytes.slice().reverse());
    const event = cpu.run();
    results.push([event, Buffer.from(cpu.state.save()), mapping === 'absent' ? null : e.read(DATA, 32)]);
  }
  return results;
}

test.for(Object.keys(cases))('%s completes inline and agrees with the interpreter', async (name, { module, oracleModule }) => {
  const jit = await loadCore({ module }), oracle = await loadCore({ module: oracleModule });
  const steps = countSteps(jit);
  const memory = /^(literal|mapped|acquire|release|exclusive)/.test(name);
  const mappings = memory ? ['aligned', 'unaligned', 'crossing', 'absent'] as const : ['aligned'] as const;
  for (const mapping of mappings) {
    using compiled = jit.newEngine({ jit: { threshold: 0 } }), interpreted = oracle.newEngine();
    const before = steps();
    expect(exercise(compiled, cases[name], mapping)).toEqual(exercise(interpreted, cases[name], mapping));
    expect(compiled.jitStats().insns).toBeGreaterThan(0);
    if (mapping === 'aligned') expect(steps() - before).toBe(0);
  }
});

test('mapped accesses observe permission changes and replacement between runs', async ({ ways }) => {
  const runs = await ways.run((core) => {
    using e = core.newEngine();
    e.map(CODE, 4096, { read: true, execute: true });
    e.write(CODE, new Uint8Array(new Uint32Array([0x14000001, 0xf9400001, 0xf9000401, 0xd4200000]).buffer));
    using cpu = e.newCpu();
    cpu.state.setX(0, DATA);
    const access = () => {
      cpu.state.pc = BigInt(CODE);
      return [cpu.run(), cpu.state.x(1)];
    };
    e.map(DATA, 4096, { read: true, write: true });
    e.write(DATA, Uint8Array.of(17));
    const first = access();
    e.protect(DATA, 4096, { read: true });
    const readOnly = access();
    e.unmap(DATA, 4096);
    const absent = access();
    e.map(DATA, 4096, { read: true, write: true });
    e.write(DATA, Uint8Array.of(93));
    return [first, readOnly, absent, access(), e.read(DATA + 8, 8)];
  });
  expect(runs.jit0.stats.compiled).toBeGreaterThan(0);
  expect(runs.aot.stats.aotMatched).toBeGreaterThan(0);
  for (const run of Object.values(runs)) expect(run.result).toEqual(runs.interp.result);
});

test.skipIf(!inject('jit').float)('an inexact helper result enables the next operation in the same block', async ({ module, oracleModule }) => {
  const compiled = await loadCore({ module }), interpreted = await loadCore({ module: oracleModule });
  const steps = countSteps(compiled);
  const run = (core: Core, enabled: boolean, fpcr: number, bits: number) => {
    using e = core.newEngine(enabled ? { jit: { threshold: 0 } } : {});
    e.map(CODE, 4096, { read: true, execute: true });
    // FMUL V0.4S,V1.4S,V1.4S twice, then FDIV V2.4S,V0.4S,V1.4S.
    e.write(CODE, new Uint8Array(new Uint32Array([0x14000001, 0x6e21dc20, 0x6e21dc20, 0x6e21fc02, 0xd4200000]).buffer));
    using cpu = e.newCpu();
    cpu.state.pc = BigInt(CODE);
    cpu.state.fpcr = fpcr;
    cpu.state.fpsr = 0;
    cpu.state.setV(1, new Uint8Array(new Uint32Array(4).fill(bits).buffer));
    return [cpu.run(), Buffer.from(cpu.state.save())];
  };
  for (const bits of [0x3f800001, 0x3f800000]) for (const mode of [0, 1, 2, 3]) {
    const before = steps();
    expect(run(compiled, true, mode << 22, bits)).toEqual(run(interpreted, false, mode << 22, bits));
    expect(steps() - before).toBe(mode === 0 && bits === 0x3f800001 ? 1 : 3);
  }
});

test('even a failed CAS needs both read and write access', async ({ module, oracleModule }) => {
  const run = (c: Core, enabled: boolean) => {
    using e = c.newEngine(enabled ? { jit: { threshold: 0 } } : {});
    e.map(CODE, 4096, { read: true, execute: true });
    e.map(DATA, 4096, { read: true, write: true });
    e.write(CODE, new Uint8Array(new Uint32Array([0x14000001, 0xc8a17c02, 0xd4200000]).buffer));
    using cpu = e.newCpu();
    cpu.state.setX(0, DATA);
    cpu.state.setX(2, 42);
    return [{ read: true, write: true }, { read: true }, { write: true }].map((permissions) => {
      e.protect(DATA, 4096, permissions);
      cpu.state.setX(1, 1);
      cpu.state.pc = BigInt(CODE);
      return [cpu.run(), Buffer.from(cpu.state.save())];
    });
  };
  expect(run(await loadCore({ module }), true)).toEqual(run(await loadCore({ module: oracleModule }), false));
});
