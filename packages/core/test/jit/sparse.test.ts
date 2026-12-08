// Pages of the page map far above a direct region, where a language runtime reserves its heap: at 64 GiB, above every host address of a
// WebAssembly build, and just below 2^47. A loop in the direct region loads, stores, runs exclusives and atomics on such a page and calls code on
// another; a second loop stores to pages of a 72 GB reservation that the host commits when the access faults, and runs again. Every way ends
// as the interpreter does, and the compiled ways ran compiled code.
import { describe, expect, test } from 'vitest';
import type { Core } from '@armuser/core';
import { WAYS, Ways } from './driver.ts';

const CODE = 0x10000n, RW = { read: true, write: true }, RX = { read: true, execute: true };
const words = (w: number[]): Buffer => Buffer.from(new Uint32Array(w).buffer);
const LOOP = words([
  0xf9000020, // l: str x0, [x1]
  0xf9400023, // ldr x3, [x1]
  0xc85f7c24, // ldxr x4, [x1]
  0xc8057c22, // stxr w5, x2, [x1]
  0xf8200026, // ldadd x0, x6, [x1]
  0xc8a77c20, // cas x7, x0, [x1]
  0xc87fa428, // ldaxp x8, x9, [x1]
  0xc82aa029, // stlxp w10, x9, x8, [x1]
  0xd63f0160, // blr x11
  0x8b060042, // add x2, x2, x6
  0xf10006b5, // subs x21, x21, #1
  0x54fffea1, // b.ne l
  0xd4200000, // brk #0
]);
const CALLEE = words([0x8b030000, 0xd65f03c0]); // add x0, x0, x3; ret
const COMMIT = words([
  0xf9000020, // l: str x0, [x1]
  0xf9400023, // ldr x3, [x1]
  0x8b030000, // add x0, x0, x3
  0x8b0c0021, // add x1, x1, x12
  0xf1000442, // subs x2, x2, #1
  0x54ffff61, // b.ne l
  0xd4200000, // brk #0
]);

type Out = { state: string; data: string; events: number };
const hex = (b: Uint8Array): string => Buffer.from(b).toString('hex');

function atomics(core: Core, at: bigint): Out {
  const e = core.newEngine();
  try {
    e.mapDirect(CODE, 0x10000n, { ...RW, execute: true });
    e.map(at, 0x1000n, RW);
    e.map(at + 0x1000n, 0x1000n, RX);
    e.write(CODE, LOOP);
    e.write(at + 0x1000n, CALLEE);
    const cpu = e.newCpu();
    const s = cpu.state;
    s.setX(0, 0x1111n); s.setX(1, at); s.setX(2, 0x2222n); s.setX(7, 0x3333n); s.setX(11, at + 0x1000n); s.setX(21, 3000n);
    s.pc = CODE;
    let events = 0;
    for (;;) {
      const ev = cpu.run();
      events++;
      if (ev.kind === 'yield') continue;
      expect(ev).toMatchObject({ kind: 'fault', fault: 'brk' });
      break;
    }
    return { state: hex(s.save()), data: hex(e.read(at, 16)), events };
  } finally {
    e.free();
  }
}

const RES = 0x10_0000_0000n, LEN = 0x11_ffff_f000n, STRIDE = 0x12345000n, PAGES = 200;
function commitOnFault(core: Core): Out & { faults: number } {
  const e = core.newEngine();
  try {
    e.mapDirect(CODE, 0x10000n, { ...RW, execute: true });
    e.write(CODE, COMMIT);
    const cpu = e.newCpu();
    const s = cpu.state;
    s.setX(0, 1n); s.setX(1, RES + 8n); s.setX(2, BigInt(PAGES)); s.setX(12, STRIDE);
    s.pc = CODE;
    let faults = 0, events = 0;
    for (;;) {
      const ev = cpu.run();
      events++;
      if (ev.kind === 'yield') continue;
      if (ev.kind === 'fault' && ev.fault === 'write' && !ev.protection && ev.addr >= RES && ev.addr < RES + LEN) {
        faults++;
        e.map(ev.addr & ~0xfffn, 0x1000n, RW);
        continue;
      }
      expect(ev).toMatchObject({ kind: 'fault', fault: 'brk' });
      break;
    }
    const data = Array.from({ length: PAGES }, (_, k) => hex(e.read(RES + 8n + BigInt(k) * STRIDE, 8))).join('');
    return { state: hex(s.save()), data, events, faults };
  } finally {
    e.free();
  }
}

describe('pages far above the direct region', () => {
  for (const at of [0x10_0000_0000n, 0x7fff_ffff_e000n]) {
    test(`loads, stores, exclusives, atomics and a call at 0x${at.toString(16)}`, async () => {
      const ways = await Ways.create();
      const r = await ways.run((core) => atomics(core, at));
      for (const w of WAYS) expect({ ...r[w].result, events: 0 }, w).toEqual({ ...r.interp.result, events: 0 });
      expect(r.jit0.stats.compiled, 'jit at threshold 0 compiled').toBeGreaterThan(0);
      expect(r.jit64.stats.compiled, 'jit at threshold 64 compiled').toBeGreaterThan(0);
      expect(r.aot.stats.aotMatched, 'aot ran installed code').toBeGreaterThan(0);
    });
  }

  test('a page committed on its fault resumes the run as the interpreter does', async () => {
    const ways = await Ways.create();
    const r = await ways.run(commitOnFault);
    expect(r.interp.result.faults).toBe(PAGES);
    for (const w of WAYS) expect({ ...r[w].result, events: 0 }, w).toEqual({ ...r.interp.result, events: 0 });
    expect(r.jit0.stats.compiled).toBeGreaterThan(0);
    expect(r.aot.stats.aotMatched).toBeGreaterThan(0);
  });
});
