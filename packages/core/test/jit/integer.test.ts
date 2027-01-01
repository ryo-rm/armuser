// @module-tag standard-jit
import { expect } from 'vitest';
import { coreTest as test } from '../fixtures.ts';
import { WAYS, firstDiff, runLoop, words } from './driver.ts';

const edges = [0n, 1n, 0x7fffffffn, 0x80000000n, 0xffffffffn, 0x7fffffffffffffffn, 0x8000000000000000n, 0xffffffffffffffffn, 0xdeadbeef80000001n];
const input = Buffer.concat([
  Buffer.from(new BigUint64Array(edges.flatMap(a => edges.flatMap(b => [a, b]))).buffer),
  Buffer.from(words(4 * 256, 107).buffer),
]);
const pairs = input.length / 16;
const bytes = (code: number[]): Buffer => Buffer.from(new Uint32Array(code).buffer);

function program(sequences: number[][]): Buffer {
  const code = [0xa9401003]; // ldp x3, x4, [x0]
  for (const sequence of sequences) code.push(...sequence, 0xd53b4206, 0xa8811825); // mrs x6, nzcv; stp x5, x6, [x1], #16
  code.push(0x91004000, 0xf1000442); // add x0, x0, #16; subs x2, x2, #1
  code.push(0x54000001 | ((-code.length & 0x7ffff) << 5), 0xd4200000);
  return bytes(code);
}

const forms: number[][] = [];
for (const sf of [0, 0x80000000]) {
  const last = sf ? 63 : 31;
  for (const rm of [3, 4, 31]) {
    forms.push([sf | 0x6b04007f, sf | 0x1a000065 | (rm << 16)]); // cmp, adc
    if (sf) forms.push([0x9bc07c65 | (rm << 16)]); // umulh
  }
  for (const op of [0x13000000, 0x33000000, 0x53000000]) for (const r of [0, 1, last]) for (const end of [0, last - 1, last]) {
    forms.push([sf | op | (sf ? 1 << 22 : 0) | (r << 16) | (end << 10) | 0x65]); // sbfm, bfm, ubfm
  }
  for (const op of [0x5ac00000, 0x5ac00400, 0x5ac00800, 0x5ac01000, 0x5ac01400]) forms.push([sf | op | 0x65]); // rbit, rev16, rev32, clz, cls
  for (const op of [0x1ac02000, 0x1ac02400, 0x1ac02800, 0x1ac02c00]) for (const rm of [3, 4]) forms.push([sf | op | (rm << 16) | 0x65]);
  for (const op of [0x1b000000, 0x1b008000]) for (const rm of [3, 4]) for (const ra of [3, 4, 5, 31]) forms.push([sf | op | (rm << 16) | (ra << 10) | 0x65]);
  for (const op of [0x72800000, 0x72a00000]) forms.push([sf | op | 0xffe5]); // movk
  for (const op of [0x2a0403e5, 0x4a0403e5, 0x2a2403e5]) forms.push([sf | op]); // orr, eor, orn with the zero register
  for (const op of [0x34000043, 0x35000043]) forms.push([sf | op, 0x910004a5]); // cbz, cbnz
  if (sf) {
    forms.push([0xdac00c65]); // rev x5, x3
    for (const op of [0x9b200000, 0x9b208000, 0x9ba00000, 0x9ba08000]) for (const ra of [3, 4, 31]) {
      forms.push([op | (4 << 16) | (ra << 10) | 0x65]); // signed and unsigned widening multiply-add/subtract
    }
  }
  for (const shift of [0, 1, last]) {
    for (const rm of [3, 4]) forms.push([sf | 0x13800065 | (sf ? 1 << 22 : 0) | (rm << 16) | (shift << 10)]); // extr, including ror
    for (const op of [0x0a000000, 0x2a000000, 0x4a000000, 0x6a000000])
      for (const invert of [0, 1]) for (const ty of [0, 1, 2, 3])
        forms.push([sf | op | (ty << 22) | (invert << 21) | 0x40065 | (shift << 10)]);
    for (const op of [0x0b000000, 0x2b000000, 0x4b000000, 0x6b000000])
      for (const ty of [0, 1, 2]) forms.push([sf | op | (ty << 22) | 0x40065 | (shift << 10)]);
  }
  for (const op of [0x11000000, 0x31000000, 0x51000000, 0x71000000])
    for (const imm of [0, 0x3ffc00, 0x7ffc00]) forms.push([sf | op | imm | 0x65]); // #0, #4095, #4095 lsl #12
  for (const op of [0x0b200000, 0x2b200000, 0x4b200000, 0x6b200000])
    for (const opt of [0, 1, 2, 3, 4, 5, 6, 7]) forms.push([sf | op | 0x41065 | (opt << 13)]); // extended register, shift 4
  for (const op of [0x33033ca5 | (sf ? 1 << 22 : 0), 0x2b050ca5, 0x6b25c4a5, 0x6a2510a5, 0x1a85b4a5])
    forms.push([0xaa0303e5, sf | op]); // mov x5, x3
  // Register 31 is SP on the left of an extended add and ZR on the right. Copy SP out to observe all 64 bits.
  forms.push([0x9100007f, sf | 0x0b3f43ff, 0x910003e5]);
  forms.push([0x9100007f, sf | 0x310007ff, 0x910003e5]); // cmn sp, #1 leaves SP intact
  for (const op of [0x12000000, 0x32000000, 0x52000000, 0x72000000]) forms.push([sf | op | 0x1c65]); // logical immediate #0xff
}

const conditions: number[][] = [];
for (const sf of [0, 0x80000000]) for (const producer of [0x2b040065, 0x6b040065, 0x6a040065]) {
  for (let cond = 0; cond < 16; cond++) {
    const flags = sf | producer;
    conditions.push([flags, 0x54000040 | cond, 0x910004a5]); // b.cond skips add x5, x5, #1
    for (const op of [0x1a840065, 0x1a840465, 0x5a840065, 0x5a840465]) conditions.push([flags, sf | op | (cond << 12)]);
    conditions.push([flags, 0x54000040 | cond, 0xf10000bf]); // b.cond skips cmp x5, #0
    conditions.push([flags, sf | 0x1a840065 | (cond << 12), 0xf10000bf]);
    conditions.push([0x1e270062, 0x1e270083, flags, 0x1e230c41 | (cond << 12), 0xf10000bf, 0x1e260025]); // fcsel s1, s2, s3; cmp; fmov w5, s1
    for (const op of [0x3a44006a, 0x7a44006a, 0x3a44086a, 0x7a44086a]) conditions.push([flags, sf | op | (cond << 12)]);
  }
}

for (const producer of [0x31000465, 0x6b040065, 0xab24c465, 0x72001c65, 0x6a240065, 0xfa44006a,
  0x3100047f, 0xeb04007f, 0xab24c47f, 0x72001c7f, 0x6a24007f]) {
  conditions.push([producer, 0x910004a5, 0xf10000bf]);
}
for (let c = 0; c < 16; c++) for (const cc of [0x3a44006a, 0xfa44086a]) conditions.push([0xeb04007f, cc, 0x1a830465 | (c << 12)]);

for (let nzcv = 0; nzcv < 16; nzcv++) for (let c = 0; c < 16; c++) {
  conditions.push([0xeb1f03ff, 0x7a441060 | nzcv, 0x9a840065 | (c << 12)]);
}

for (const [name, sequences] of [['forms', forms], ['conditions', conditions]] as const) {
  test(name, async ({ ways }) => {
    for (let at = 0; at < sequences.length; at += 96) {
      const batch = sequences.slice(at, at + 96);
      const r = await ways.run(core => runLoop(core, program(batch), input, pairs, 16 * pairs * batch.length));
      expect(r.jit0.stats.compiled).toBeGreaterThan(0);
      expect(r.jit0.stats.refused).toBe(0);
      expect(r.aot.stats.aotMatched).toBeGreaterThan(0);
      for (const way of WAYS) {
        const record = firstDiff(r[way].result.out, r.interp.result.out, 16);
        const sequence = batch[record % batch.length];
        expect(record, way + ' words ' + sequence?.map(w => (w >>> 0).toString(16)).join(' ')).toBe(-1);
        expect(r[way].result.state.equals(r.interp.result.state)).toBe(true);
      }
    }
  });
}

test('an aliased extract uses a shorter rotate', async ({ ways }) => {
  const sizes = [];
  for (const rm of [3, 4]) {
    await ways.run(core => runLoop(core, program([[0x13801865 | (rm << 16)]]), input, pairs, 16 * pairs));
    sizes.push(ways.recorded[0].code.length);
  }
  expect(sizes[0]).toBeLessThan(sizes[1]);
});

test('adjacent integer operations forward the result at the consumer width', async ({ ways }) => {
  const nop = 0xd503201f;
  for (const [first, second] of [
    [0x31000465, 0xca050085], // adds w5, w3, #1 followed by eor x5, x4, x5
    [0xca040065, 0x2b050ca5], // eor x5, x3, x4 followed by adds w5, w5, w5, lsl #3
    [0x91000467, 0x910004e5], // add x7, x3, #1 followed by add x5, x7, #1
  ]) {
    const sizes = [];
    for (const seq of [[nop, first, second], [first, nop, second]]) {
      const r = await ways.run(core => runLoop(core, program([seq]), input, pairs, 16 * pairs));
      for (const way of WAYS) {
        expect(r[way].result.out.equals(r.interp.result.out)).toBe(true);
        expect(r[way].result.state.equals(r.interp.result.state)).toBe(true);
      }
      sizes.push(ways.recorded[0].code.length);
    }
    expect(sizes[0]).toBeLessThan(sizes[1]);
  }
});

test('an overwritten result can stay local while its flags remain visible', async ({ ways }) => {
  const sizes = [];
  for (const rd of [5, 7]) {
    const seq = [0xab040060 | rd, 0x91000465]; // adds xd, x3, x4 followed by add x5, x3, #1
    const r = await ways.run(core => runLoop(core, program([seq]), input, pairs, 16 * pairs));
    for (const way of WAYS) {
      expect(r[way].result.out.equals(r.interp.result.out)).toBe(true);
      expect(r[way].result.state.equals(r.interp.result.state)).toBe(true);
    }
    sizes.push(ways.recorded[0].code.length);
  }
  expect(sizes[0]).toBeLessThan(sizes[1]);
});

test('a compare forwards its unsigned predicate to the next select', async ({ ways }) => {
  const nop = 0xd503201f, cmp = 0x6b04007f, sel = 0x9a848065; // cmp w3, w4; csel x5, x3, x4, hi
  const sizes = [];
  for (const seq of [[nop, cmp, sel], [cmp, nop, sel]]) {
    const r = await ways.run(core => runLoop(core, program([seq]), input, pairs, 16 * pairs));
    for (const way of WAYS) expect(r[way].result.out.equals(r.interp.result.out)).toBe(true);
    sizes.push(ways.recorded[0].code.length);
  }
  expect(sizes[0]).toBeLessThan(sizes[1]);
});

test('a fault and a second entry observe the architectural flags', async ({ ways }) => {
  const cmp = 0xeb04007f, adds = 0xab040065;
  const code = bytes([adds, 0xb4000043, cmp, 0x9a84b065, cmp, 0xf94000e6, adds, 0xd4200000]);
  const r = await ways.run(core => {
    using e = core.newEngine();
    e.map(0x10000, 4096, { read: true, write: true, execute: true });
    e.write(0x10000, code);
    using cpu = e.newCpu();
    return edges.map(a => {
      cpu.state.pc = 0x10000n; cpu.state.pstate = 0x1000000;
      cpu.state.setX(3, a); cpu.state.setX(4, 1n);
      const event = cpu.run();
      expect(event.kind).toBe('fault');
      expect(cpu.state.pc).toBe(0x10014n);
      return [cpu.state.x(5), cpu.state.pstate];
    });
  });
  expect(r.jit0.stats.compiled).toBeGreaterThan(0);
  for (const way of WAYS) expect(r[way].result).toEqual(r.interp.result);
});

test('only a straight-line overwrite makes the earlier flags dead', async ({ ways }) => {
  for (const entry of [0, 2, 3]) {
    const sizes = [];
    for (const first of [0x8b040065, 0xab040065]) { // add or adds x5, x3, x4
      const seq = [entry ? 0xb4000003 | (entry << 5) : 0xd503201f, first, 0x910004a5, 0xf10000bf]; // add x5, x5, #1; cmp x5, #0
      const r = await ways.run(core => runLoop(core, program([seq]), input, pairs, 16 * pairs));
      for (const way of WAYS) expect(r[way].result.out.equals(r.interp.result.out)).toBe(true);
      sizes.push(ways.recorded[0].code.length);
    }
    if (entry) expect(sizes[1]).toBeGreaterThan(sizes[0]);
    else expect(sizes[1]).toBe(sizes[0]);
  }
});

const setters = [
  0x31000465, 0x71000465, 0x2b040065, 0x6b040065, 0x2b244465, 0x6b244465, // adds and subs, immediate, shifted and extended
  0x72001c65, 0x6a040065, 0x6a240065, // ands and bics
  0x3a040065, 0x7a040065, // adcs and sbcs
  0x3a44006a, 0x7a44006a, 0x3a44086a, 0x7a44086a, // ccmn and ccmp
].flatMap(op => [op, op | 0x80000000]);
for (const size of [0, 0x400000, 0xc00000]) {
  for (const op of [0x1e232040, 0x1e202048, 0x1e230445]) setters.push(size | op, size | op | 16); // fcmp, fccmp and signalling forms
}

test('a page exit and an instruction fetch fault expose the flags of the last instruction', async ({ ways }) => {
  const r = await ways.run(core => {
    using e = core.newEngine();
    using cpu = e.newCpu();
    return setters.map((op, i) => {
      const base = 0x10000 + 8192 * i;
      e.map(base, 4096, { read: true, write: true, execute: true });
      e.write(base + 4092, bytes([op]));
      cpu.state.pc = BigInt(base + 4092);
      cpu.state.pstate = 0x41000000;
      cpu.state.setX(3, 0x7fffffff7fffffffn);
      cpu.state.setX(4, 1n);
      const event = cpu.run();
      expect(event.kind).toBe('fault');
      expect(cpu.state.pc).toBe(BigInt(base + 4096));
      return [event, cpu.state.pstate, cpu.state.x(5)];
    });
  });
  expect(r.aot.stats.aotMatched).toBeGreaterThan(0);
  for (const way of WAYS) expect(r[way].result).toEqual(r.interp.result);
});

test('a stop between a setter and branch, a taken budget stop and a fault preserve NZCV', async ({ ways }) => {
  const r = await ways.run(core => {
    using e = core.newEngine();
    using cpu = e.newCpu();
    e.map(0x10000, 4096, { read: true, write: true, execute: true });
    const results = [];
    let budgetStops = 0;
    for (const [i, op] of setters.entries()) {
      const pc = 0x10000 + i * 16;
      e.write(pc, bytes([op, 0x54000040, 0xeb04007f, 0xf94000e6])); // b.eq load; cmp x3, x4; ldr x6, [x7]
    }
    for (let i = 0; i < setters.length; i++) {
      const pc = BigInt(0x10000 + i * 16);
      for (const a of [0n, 1n, 0xffffffffffffffffn]) {
        for (const stop of ['fault', 'budget', 'step', 'breakpoint']) {
          cpu.state.pc = pc;
          cpu.state.pstate = 0x41000000;
          cpu.state.setX(3, a);
          cpu.state.setX(4, 1n);
          if (stop === 'breakpoint') e.setBreakpoints([pc + 4n]);
          const event = cpu.run({ budget: stop === 'budget' ? 2 : stop === 'step' ? 1 : 0, exact: stop === 'step' });
          if (stop === 'fault') expect(event.kind).toBe('fault');
          if (stop === 'budget' && event.kind === 'yield') {
            expect(event.reason).toBe('budget');
            expect(cpu.state.pc).toBe(pc + 12n);
            budgetStops++;
          }
          results.push([event, cpu.state.pc, cpu.state.pstate, cpu.state.x(5)]);
          if (stop === 'breakpoint') e.setBreakpoints([]);
          if (stop === 'step' || stop === 'breakpoint') {
            expect(cpu.state.pc).toBe(pc + 4n);
            results.push([cpu.run(), cpu.state.pc, cpu.state.pstate]);
          }
        }
      }
    }
    expect(budgetStops).toBeGreaterThan(0);
    return results;
  });
  expect(r.jit0.stats.compiled).toBeGreaterThan(0);
  expect(r.aot.stats.aotMatched).toBeGreaterThan(0);
  for (const way of WAYS) expect(r[way].result).toEqual(r.interp.result);
});

test('a select sees the forwarded sum and its flags with and without an exact budget stop', async ({ ways }) => {
  const r = await ways.run(core => {
    using e = core.newEngine();
    using cpu = e.newCpu();
    e.map(0x10000, 4096, { read: true, write: true, execute: true });
    // The first sum can stay local. The select needs both the second sum and the flag setter's result.
    e.write(0x10000, bytes([
      0x91000467, 0x910004e7, 0xb10004e5, // add x7, x3, #1; add x7, x7, #1; adds x5, x7, #1
      0x9a8700a6, 0xf10000df, 0xd4200000, // csel x6, x5, x7, eq; cmp x6, #0; brk
    ]));
    const results = [];
    for (const a of [0n, 0xfffffffffffffffdn, 0x7ffffffffffffffdn]) {
      for (const stop of [false, true]) {
        cpu.state.pc = 0x10000n;
        cpu.state.pstate = 0x41000000;
        cpu.state.setX(3, a);
        cpu.state.setX(5, 42n);
        if (stop) {
          const event = cpu.run({ budget: 3, exact: true });
          expect(event.kind).toBe('yield');
          expect(cpu.state.pc).toBe(0x1000cn);
          results.push([event, cpu.state.pstate, cpu.state.x(5), cpu.state.x(7)]);
        }
        results.push([cpu.run(), cpu.state.pc, cpu.state.pstate, cpu.state.x(5), cpu.state.x(6), cpu.state.x(7)]);
      }
    }
    return results;
  });
  expect(r.jit0.stats.compiled).toBeGreaterThan(0);
  expect(r.aot.stats.aotMatched).toBeGreaterThan(0);
  for (const way of WAYS) expect(r[way].result).toEqual(r.interp.result);
});

test('a select with a single use of NZCV records less code than a select reading saved flags', async ({ ways }) => {
  const sizes = [];
  for (const op of [0xea040065, 0x8a040065]) { // ands or and x5, x3, x4
    const seq = [op, 0x9a840065, 0xf10000bf]; // csel x5, x3, x4, eq; cmp x5, #0
    const r = await ways.run(core => runLoop(core, program([seq]), input, pairs, 16 * pairs));
    for (const way of WAYS) expect(r[way].result.out.equals(r.interp.result.out)).toBe(true);
    sizes.push(ways.recorded[0].code.length);
  }
  expect(sizes[0]).toBeLessThan(sizes[1]);
});
