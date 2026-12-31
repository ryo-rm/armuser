import { expect, inject } from 'vitest';
import { loadCore, type Core } from '@armuser/core';
import { coreTest as test } from '../fixtures.ts';
import { OREC, REC, code as fpCode, runs } from './fp_records.ts';
import { WAYS, core, countSteps, firstDiff, runLoop, stats, words } from './driver.ts';

const CODE = 0x40000;

const floatCases: Record<string, number> = {
  'fadd H': 0x1ee22820, 'fsub H': 0x1ee23820, 'fnmul H': 0x1ee28820, 'faddp H': 0x5e30d820,
  'fadd 4H': 0x0e421420, 'fsub 4H': 0x0ec21420, 'faddp 4H': 0x2e421420,
  'fadd 8H': 0x4e421420, 'fsub 8H': 0x4ec21420, 'faddp 8H': 0x6e421420,
  'fccmp S': 0x1e22e420, 'fcsel S': 0x1e22cc20, 'fabs S': 0x1e20c020, 'fneg S': 0x1e214020,
  'fmadd S': 0x1f020420, 'fmsub S': 0x1f028420, 'fnmadd S': 0x1f220420, 'fnmsub S': 0x1f228420,
  'fcvt S,D': 0x1e624020, 'fcvt D,S': 0x1e22c020,
};
for (const [form, bits] of Object.entries({ '2S': 0, '4S': 0x40000000, '2D': 0x40400000, S: 0x50000000, D: 0x50400000 })) {
  for (const [op, word] of Object.entries({
    fabd: 0x2ea2d420, fcmgt: 0x2ea2e420, fcmge: 0x2e22e420, fcmeq: 0x0e22e420,
    'fcmgt zero': 0x0ea0c820, 'fcmge zero': 0x2ea0c820, 'fcmeq zero': 0x0ea0d820, 'fcmlt zero': 0x0ea0e820, 'fcmle zero': 0x2ea0d820,
    scvtf: 0x0e21d820, ucvtf: 0x2e21d820, fcvtzs: 0x0ea1b820, fcvtzu: 0x2ea1b820,
  })) floatCases[op + ' ' + form] = word | bits;
  const scalar = form.length === 1;
  if (scalar) {
    const d = bits & 0x400000;
    floatCases['fsqrt ' + form] = 0x1e21c020 | d;
    floatCases['fnmul ' + form] = 0x1e228820 | d;
    floatCases['fadd ' + form] = 0x1e222820 | d;
    floatCases['fsub ' + form] = 0x1e223820 | d;
    floatCases['faddp ' + form] = 0x7e30d820 | d;
  } else {
    floatCases['fadd ' + form] = 0x0e22d420 | bits;
    floatCases['fsub ' + form] = 0x0ea2d420 | bits;
    floatCases['faddp ' + form] = 0x2e22d420 | bits;
  }
  if (form.endsWith('S')) {
    floatCases['frecps ' + form] = 0x0e22fc20 | bits;
    floatCases['frsqrts ' + form] = 0x0ea2fc20 | bits;
  }
  const elem = form.endsWith('D') ? 0x000708e0 : 0x00220020;
  for (const [op, word] of Object.entries({ fmul: 0x0f809000, fmla: 0x0f801000, fmls: 0x0f805000 })) {
    floatCases[op + ' element ' + form] = word | bits | elem;
  }
}
for (const [form, bits] of Object.entries({ SW: 0, DW: 0x400000, SX: 0x80000000, DX: 0x80400000 })) {
  for (const [op, word] of Object.entries({ scvtf: 0x1e2200a0, ucvtf: 0x1e2300a0, fcvtzs: 0x1e380026, fcvtzu: 0x1e390026 })) {
    floatCases[op + ' ' + form] = word | bits;
  }
}

test('ordinary operands complete each inline float form without step', async ({ jit, module, oracleModule }) => {
  const compiled = await loadCore({ module }), interpreted = await loadCore({ module: oracleModule });
  const steps = countSteps(compiled);
  function run(c: Core, word: number, enabled: boolean, fpcr = 0, fpsr = 16) {
    using e = c.newEngine(enabled ? { jit: { threshold: 0 } } : {});
    e.map(CODE, 4096, { read: true, execute: true });
    e.write(CODE, new Uint8Array(new Uint32Array([0x14000001, word, 0xd4200000]).buffer));
    using cpu = e.newCpu();
    cpu.state.pc = BigInt(CODE);
    cpu.state.fpcr = fpcr;
    cpu.state.fpsr = fpsr;
    cpu.state.setX(5, 123);
    for (const [r, bits] of [[1, 0x3f903e00], [2, 0x40004000]]) cpu.state.setV(r, new Uint8Array(new Uint32Array(4).fill(bits).buffer));
    cpu.state.setV(7, new Uint8Array(new Float64Array([1.5, 1.5]).buffer));
    expect(cpu.run()).toMatchObject({ kind: 'fault', fault: 'brk' });
    if (enabled) expect(e.jitStats().insns).toBeGreaterThan(0);
    return Buffer.from(cpu.state.save());
  }
  for (const [name, word] of Object.entries(floatCases)) {
    const fused = /^fn?m(add|sub) S$/.test(name);
    if (!jit.float && !fused) continue;
    const before = steps();
    expect(run(compiled, word, true).equals(run(interpreted, word, false)), name).toBe(true);
    expect(steps() - before, name).toBe(0);
    if (fused || /^f(add|sub|sqrt) /.test(name)) {
      for (const [fpcr, fpsr] of [[0, 0], [1 << 22, 16], [1 << 26, 16]]) {
        const start = steps();
        const result = run(compiled, word, true, fpcr, fpsr);
        expect(result.equals(run(interpreted, word, false, fpcr, fpsr)), name).toBe(true);
        expect(steps() - start, name).toBe(1);
      }
    }
  }
});

test.skipIf(!inject('jit').float)('conversion, comparison and element records agree with integer kernels', async ({ jit, module, oracleModule }) => {
  const compiled = await core(module, 0), oracle = await core(oracleModule, null);
  const forms = Object.entries(floatCases);
  for (let k = 0; k < forms.length; k += 8) {
    const group = forms.slice(k, k + 8);
    // LDP W3,W4, MSR FPCR,X3, LDR X5 and LDR Q1,Q2,Q7.
    const loop = [0x29401003, 0xd51b4403, 0xf9400405, 0x3dc00401, 0x3dc00802, 0x3dc00c07];
    for (const [, word] of group) {
      loop.push(0x3dc01000, 0xd51b4424, word, 0xd53b4428, 0x3d800020, 0xa9012026, 0x91008021);
    }
    loop.push(0x91014000, 0xf1000442);
    loop.push(0x54000001 | ((-loop.length & 0x7ffff) << 5), 0xd4200000);
    const code = Buffer.from(new Uint32Array(loop).buffer);
    const n = 32768;
    for (let j = 0; j < 64 * jit.soak; j++) {
      const data = words(n * 20, k * 64 + j);
      for (let r = 0; r < n; r++) {
        if (r % 4 !== 0) data[r * 20] = 0;
        data[r * 20 + 1] = r % 5 ? 16 : 0;
        if (r % 3 === 0) data.set([0, 0x3ff80000, 0, 0x3ff80000], r * 20 + 12);
      }
      const run = (c: Core) => runLoop(c, code, new Uint8Array(data.buffer), n, n * group.length * 32);
      const want = run(oracle), got = run(compiled);
      const at = firstDiff(want.out, got.out, 32);
      expect(at, group[at % group.length]?.[0] + ' in batch ' + j).toBe(-1);
      expect(got.state.equals(want.state)).toBe(true);
    }
  }
  expect(stats(compiled).compiled).toBeGreaterThan(0);
});

test.skipIf(!inject('jit').float)('FMLA rows share converted inputs and replay exceptional lanes in order', async ({ jit, module, oracleModule }) => {
  const compiled = await loadCore({ module }), oracle = await loadCore({ module: oracleModule });
  const steps = countSteps(compiled);
  const code = [0x14000001];
  for (let k = 0; k < 4; k++) {
    for (let j = 0; j < 4; j++) code.push(0x4f841010 + (k << 16) + 4 * k + 33 * j);
  }
  code.push(0x4f841000, 0x4f841021, 0x4f841010, 0x4f841010, 0xd4200000);
  function run(c: Core, enabled: boolean, program: number[]) {
    using e = c.newEngine(enabled ? { jit: { threshold: 0 } } : {});
    e.map(CODE, 4096, { read: true, execute: true });
    e.write(CODE, new Uint8Array(new Uint32Array(program).buffer));
    using cpu = e.newCpu();
    const out: Buffer[] = [];
    for (let i = 0; i < 256 * jit.soak; i++) {
      const s = cpu.state;
      s.pc = BigInt(CODE);
      s.setX(0, i & 1);
      s.fpsr = i % 7 === 6 ? 0 : 16;
      s.fpcr = i % 5 === 4 ? 1 << 22 : (i & 1) << 24;
      const input = words(128, i);
      if (i % 4 < 2) input.fill(0x3f800000);
      if (i < 2) {
        for (let j = 0; j < 16; j++) {
          input[j] = 0x3f800000 + (j << 18);
          input[64 + j] = 0x40000000 + (j << 19);
        }
      }
      if (i >= 4 && i % 4 < 2) {
        const edge = [0xbf800000, 1, 0x33800000, 0x7f800000, 0x7f800001, 0x80000000];
        input[64 + (i >> 2) % 16] = edge[(i >> 2) % edge.length];
      }
      if (i === 8) {
        input.fill(0x3f800800, 0, 4);
        input[16] = 0x3f800800;
        input.set([0x21800000, 0x29000000, 0xa1800000, 0], 64);
      }
      for (let r = 0; r < 32; r++) s.setV(r, new Uint8Array(input.buffer, 16 * r, 16));
      const before = steps();
      expect(cpu.run()).toMatchObject({ kind: 'fault', fault: 'brk' });
      if (enabled && i < 2) expect(steps()).toBe(before);
      out.push(Buffer.from(s.save()));
    }
    if (enabled) expect(e.jitStats().codeBytes).toBeLessThan(9500);
    return Buffer.concat(out);
  }
  for (const program of [code, [0xb4000060, ...code.slice(1)]]) {
    expect(run(compiled, true, program).equals(run(oracle, false, program))).toBe(true);
  }
});

test.skipIf(!inject('jit').float)('grouped FMLA checks both magnitude bounds and every lane class before committing the row', async ({ jit, module, oracleModule }) => {
  const compiled = await loadCore({ module }), oracle = await loadCore({ module: oracleModule });
  const steps = countSteps(compiled);
  const program = new Uint32Array([0x14000001, 0x4f841010, 0x4f841031, 0x4f841052, 0x4f841073, 0xd4200000]);
  const values = [0x0087ffff, 0x00880000, 0x7f77ffff, 0x7f780000, 0, 1, 0x007fffff, 0x3f800000, 0x7f800000, 0x7fc00123, 0x7f800123];
  function run(c: Core, enabled: boolean) {
    using e = c.newEngine(enabled ? { jit: { threshold: 0 } } : {});
    e.map(CODE, 4096, { read: true, execute: true });
    e.write(CODE, new Uint8Array(program.buffer));
    using cpu = e.newCpu();
    const out: Buffer[] = [];
    for (const sign of [0, 0x80000000]) for (const value of values) for (let lane = 0; lane < 16; lane++) {
      const s = cpu.state;
      s.pc = BigInt(CODE);
      s.fpsr = 16;
      const input = new Uint32Array(20).fill(0x3f800000);
      input[lane] = sign | value;
      for (let r = 0; r < 5; r++) s.setV(r, new Uint8Array(input.buffer, 16 * r, 16));
      for (let r = 16; r < 20; r++) s.setV(r, new Uint8Array(16));
      const before = steps();
      expect(cpu.run()).toMatchObject({ kind: 'fault', fault: 'brk' });
      if (enabled && !jit.relaxed && values.indexOf(value) < 4) {
        expect(steps() - before).toBe(value === 0x0087ffff || value === 0x7f780000 ? 4 : 0);
      }
      out.push(Buffer.from(s.save()));
    }
    return Buffer.concat(out);
  }
  expect(run(compiled, true).equals(run(oracle, false))).toBe(true);
});

test.for([0x1f000000, 0x1f008000, 0x1f200000, 0x1f208000])('scalar fused multiply-add %i', async (word, { ways }) => {
  const subtract = word === 0x1f008000 || word === 0x1f200000;
  // S0 is the addend of both operations. The first overwrites it and the second reads the new value.
  for (const [input, , alias] of runs(subtract ? 'fmls_v2' : 'fmla_v2', 65536)) {
    const program = fpCode([word, 0, 0, subtract ? 'fms' : 'fma'], 0, alias);
    const n = input.length / REC;
    const r = await ways.run((c) => runLoop(c, program, input, n, n * OREC));
    expect(r.jit0.stats.compiled).toBeGreaterThan(0);
    expect(r.aot.stats.aotMatched).toBeGreaterThan(0);
    for (const way of WAYS) {
      expect(firstDiff(r[way].result.out, r.interp.result.out, OREC), way).toBe(-1);
      expect(r[way].result.state.equals(r.interp.result.state), way).toBe(true);
    }
  }
});

test.for(['exit', 'budget', 'fault', 'helper'])('loop accumulators at %s', async (stop, { ways }) => {
  // Two post-index LDPs, FMLA V0, FADD V3 from V0, FMUL V6, FSUB V7, SUBS and B.NE.
  const loop = [0xacc10801, 0xacc11404, 0x4e22cc20, 0x4e20d463, 0x6e22dcc6, 0x4ea4d4e7, 0xf1000442, 0x54ffff21, 0xd4200000];
  const r = await ways.run((c) => {
    using e = c.newEngine();
    e.map(CODE, 4096, { read: true, execute: true });
    e.write(CODE, new Uint8Array(new Uint32Array(loop).buffer));
    const data = 0x100000;
    e.mapDirect(data, 4096, { read: true, write: true });
    const input = new Float32Array(1024).fill(1.25);
    if (stop === 'helper') new Uint32Array(input.buffer)[16] = 0x7f800001;
    e.write(data, new Uint8Array(input.buffer));
    using cpu = e.newCpu();
    cpu.state.pc = BigInt(CODE);
    cpu.state.fpsr = 16;
    cpu.state.setX(0, stop === 'fault' ? data + 4096 - 160 : data);
    cpu.state.setX(2, 4);
    for (const n of [0, 3, 6, 7]) cpu.state.setV(n, new Uint8Array(new Float32Array(4).fill(n + 1).buffer));
    const event = cpu.run({ budget: stop === 'budget' ? 13 : 0 });
    return { event, state: Buffer.from(cpu.state.save()) };
  });
  expect(r.interp.result.event).toMatchObject(stop === 'budget' ? { kind: 'yield' } : { fault: stop === 'fault' ? 'read' : 'brk' });
  expect(r.jit0.stats.compiled).toBeGreaterThan(0);
  expect(r.aot.stats.aotMatched).toBeGreaterThan(0);
  for (const way of WAYS) expect(r[way].result, way).toEqual(r.interp.result);
});

test.for([
  {
    name: 'B.NE after clearing the accumulator',
    // FMLA V0, SUBS X2, B.NE, MOV V5,V0, MOVI V0,#0, ADD X2,#2, SUBS X7, B.NE, BRK
    code: [0x4e22cc20, 0xf1000442, 0x54ffffc1, 0x4ea01c05, 0x4f000400, 0x91000842, 0xf10004e7, 0x54ffff21, 0xd4200000],
    inputs: [1, 1, 1], counter: 7, trips: 2, output: 5, expected: 2,
  },
  {
    name: 'CBNZ after adding to the accumulator',
    // FADD V0,V0,V1, SUBS X2, B.NE, FADD V0,V0,V2, MOV X2,#2, SUB X3, CBNZ X3, BRK
    code: [0x4e21d400, 0xf1000442, 0x54ffffc1, 0x4e22d400, 0xd2800042, 0xd1000463, 0xb5ffff43, 0xd4200000],
    inputs: [1, 2, 3, 4], counter: 3, trips: 3, output: 0, expected: 22,
  },
])('second back edge via $name', async ({ code, inputs, counter, trips, output, expected }, { ways }) => {
  const r = await ways.run((c) => {
    using e = c.newEngine();
    e.map(CODE, 4096, { read: true, execute: true });
    e.write(CODE, new Uint8Array(new Uint32Array(code).buffer));
    using cpu = e.newCpu();
    const s = cpu.state;
    s.pc = BigInt(CODE);
    s.fpsr = 16;
    s.setX(2, 2);
    s.setX(counter, trips);
    for (const [n, value] of inputs.entries()) s.setV(n, new Uint8Array(new Float32Array(4).fill(value).buffer));
    const event = cpu.run();
    return { event, lanes: new Float32Array(s.v(output).slice().buffer), state: Buffer.from(s.save()) };
  });
  expect(r.interp.result.event).toMatchObject({ fault: 'brk' });
  expect(r.interp.result.lanes).toEqual(new Float32Array(4).fill(expected));
  expect(r.jit0.stats.compiled).toBeGreaterThan(0);
  expect(r.aot.stats.aotMatched).toBeGreaterThan(0);
  for (const way of WAYS) expect(r[way].result, way).toEqual(r.interp.result);
});

test('a dense page of scalar fused multiply-adds compiles within a bounded size', async ({ ways }) => {
  const code = new Uint32Array(1024).fill(0x1f020020); // FMADD S0,S1,S2,S0
  code[1023] = 0xd4200000;
  const r = await ways.run((c) => {
    using e = c.newEngine();
    e.map(CODE, 4096, { read: true, execute: true });
    e.write(CODE, new Uint8Array(code.buffer));
    using cpu = e.newCpu();
    cpu.state.pc = BigInt(CODE);
    cpu.state.fpsr = 16;
    for (const n of [0, 1, 2]) cpu.state.setV(n, new Uint8Array(new Float32Array(4).fill(n + 1).buffer));
    const event = cpu.run();
    return { event, state: Buffer.from(cpu.state.save()), bytes: e.jitStats().codeBytes };
  });
  expect(r.interp.result.event).toMatchObject({ fault: 'brk', addr: BigInt(CODE + 4092) });
  expect(r.jit0.stats).toMatchObject({ compiled: 1, refused: 0 });
  expect(r.jit0.result.bytes).toBeLessThan(64 * 1024);
  expect(r.aot.stats.aotMatched).toBeGreaterThan(0);
  for (const way of WAYS) {
    expect(r[way].result.event, way).toEqual(r.interp.result.event);
    expect(r[way].result.state, way).toEqual(r.interp.result.state);
  }
});
