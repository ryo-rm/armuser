// @module-tag standard-jit
// Control flow, invalidation and slow memory paths of compiled code (jit/) against the interpreter, at budgets 0, 1, 7 and 1000, with
// the code in a direct region and in the page map. The directed program leaves its pages through the shared link (constant and register
// targets, a fall-through into the next page), calls a page that shares an entry of the page map's table of code pages with another
// (vmem.rs, JIT_CODE) and loads from a page that shares a remembered-page entry (NEAR), crosses page ends with loads and stores, and
// rewrites code, its own page and another, with and without a flush. At each system call the host rewrites, invalidates, unmaps or
// protects code, or aims a probe at read-only, unmapped or page-crossing addresses. The random programs mix integer and FP arithmetic,
// loads and stores, branches and calls over four pages. Every way stops with the events, final state, data and code of the interpreter.
import { describe, expect, inject } from 'vitest';
import { packAot, type Core } from '@armuser/core';
import { createHash } from 'node:crypto';
import { coreTest as test } from '../fixtures.ts';
import { WAYS, type Ways, aotSection } from './driver.ts';
import { pageOpcodes } from '../../../../tests/support/wasm_ops.ts';
import { withIndex } from '../../../../tests/support/aot.ts';

const u = (x: number): number => x >>> 0;
const MOVZX = (d: number, imm: number, hw = 0): number => u(0xd2800000 | (hw << 21) | ((imm & 0xffff) << 5) | d);
const MOVKX = (d: number, imm: number, hw = 0): number => u(0xf2800000 | (hw << 21) | ((imm & 0xffff) << 5) | d);
const MOVZW = (d: number, imm: number, hw = 0): number => u(0x52800000 | (hw << 21) | ((imm & 0xffff) << 5) | d);
const MOVKW = (d: number, imm: number, hw = 0): number => u(0x72800000 | (hw << 21) | ((imm & 0xffff) << 5) | d);
const mov64 = (d: number, v: number | bigint): number[] => [0, 1, 2, 3].map((h) => (h ? MOVKX : MOVZX)(d, Number((BigInt(v) >> BigInt(16 * h)) & 0xffffn), h));
const R3 = (op: number, d: number, n: number, m: number, sh = 0, sht = 0): number => u(op | (sht << 22) | (m << 16) | (sh << 10) | (n << 5) | d);
const ADDX = 0x8b000000, SUBX = 0xcb000000, ADDSX = 0xab000000, SUBSX = 0xeb000000, ANDX = 0x8a000000, ORRX = 0xaa000000, EORX = 0xca000000;
const LSLV = 0x9ac02000, LSRV = 0x9ac02400, ASRV = 0x9ac02800, RORV = 0x9ac02c00, UDIV = 0x9ac00800, SDIV = 0x9ac00c00;
const MADD = (d: number, n: number, m: number, a: number, w: boolean): number => u((w ? 0x1b000000 : 0x9b000000) | (m << 16) | (a << 10) | (n << 5) | d);
const CSEL = (op: number, d: number, n: number, m: number, c: number, w: boolean): number => u((op & (w ? 0x7fffffff : 0xffffffff)) | (m << 16) | (c << 12) | (n << 5) | d);
const ADDWI = (d: number, n: number, imm: number): number => u(0x11000000 | (imm << 10) | (n << 5) | d);
const ADDXI = (d: number, n: number, imm: number): number => u(0x91000000 | (imm << 10) | (n << 5) | d);
const SUBSXI = (d: number, n: number, imm: number): number => u(0xf1000000 | (imm << 10) | (n << 5) | d);
const LSLWI = (d: number, n: number, s: number): number => u(0x53000000 | (((32 - s) & 31) << 16) | ((31 - s) << 10) | (n << 5) | d);
const LDURX = (t: number, n: number, imm: number): number => u(0xf8400000 | ((imm & 0x1ff) << 12) | (n << 5) | t);
const STURX = (t: number, n: number, imm: number): number => u(0xf8000000 | ((imm & 0x1ff) << 12) | (n << 5) | t);
const LDPX = (t: number, t2: number, n: number, imm: number): number => u(0xa9400000 | (((imm / 8) & 0x7f) << 15) | (t2 << 10) | (n << 5) | t);
const STPX = (t: number, t2: number, n: number, imm: number): number => u(0xa9000000 | (((imm / 8) & 0x7f) << 15) | (t2 << 10) | (n << 5) | t);
const LDRX = (t: number, n: number, imm: number): number => u(0xf9400000 | ((imm / 8) << 10) | (n << 5) | t);
const STRX = (t: number, n: number, imm: number): number => u(0xf9000000 | ((imm / 8) << 10) | (n << 5) | t);
const STRW = (t: number, n: number, imm: number): number => u(0xb9000000 | ((imm / 4) << 10) | (n << 5) | t);
const LDRW = (t: number, n: number, imm: number): number => u(0xb9400000 | ((imm / 4) << 10) | (n << 5) | t);
const LDRSW = (t: number, n: number, imm: number): number => u(0xb9800000 | ((imm / 4) << 10) | (n << 5) | t);
const STRB = (t: number, n: number, imm: number): number => u(0x39000000 | (imm << 10) | (n << 5) | t);
const STRH = (t: number, n: number, imm: number): number => u(0x79000000 | ((imm / 2) << 10) | (n << 5) | t);
const LDRXR = (t: number, n: number, m: number): number => u(0xf8606800 | (m << 16) | (n << 5) | t);
const STRXR = (t: number, n: number, m: number): number => u(0xf8206800 | (m << 16) | (n << 5) | t);
const FMOVDX = (d: number, n: number): number => u(0x9e670000 | (n << 5) | d), FMOVXD = (d: number, n: number): number => u(0x9e660000 | (n << 5) | d);
const FOPS = [0x1e602800, 0x1e603800, 0x1e600800, 0x1e601800]; // fadd, fsub, fmul, fdiv (double)
const TBZ = (t: number, b: number, off: number): number => u(0x36000000 | ((b & 0x1f) << 19) | (((off >> 2) & 0x3fff) << 5) | t);
const BCOND = (c: number, off: number): number => u(0x54000000 | (((off >> 2) & 0x7ffff) << 5) | c);
const CBZ = (t: number, off: number): number => u(0xb4000000 | (((off >> 2) & 0x7ffff) << 5) | t), CBNZ = (t: number, off: number): number => u(0xb5000000 | (((off >> 2) & 0x7ffff) << 5) | t);
const B = (off: number): number => u(0x14000000 | ((off >> 2) & 0x3ffffff)), BL = (off: number): number => u(0x94000000 | ((off >> 2) & 0x3ffffff));
const BLR = (n: number): number => u(0xd63f0000 | (n << 5)), RET = 0xd65f03c0, NOP = 0xd503201f, BRK = 0xd4200000, SVC0 = 0xd4000001;
const DCCVAU = (t: number): number => u(0xd50b7b20 | t), ICIVAU = (t: number): number => u(0xd50b7520 | t), DSB = 0xd5033b9f, ISB = 0xd5033fdf;

// Words at addresses, with labels resolved when done.
class Asm {
  private readonly w: Uint32Array;
  private readonly fix: [number, (off: number) => number, string | number][] = [];
  private readonly lab: Record<string, number> = {};
  private readonly base: number;
  pc: number;
  constructor(base: number, size: number) { this.base = base; this.w = new Uint32Array(size / 4).fill(BRK); this.pc = base; }
  at(a: number): this { this.pc = a; return this; }
  put(...ws: (number | number[])[]): this { for (const x of ws.flat()) { this.w[(this.pc - this.base) / 4] = u(x); this.pc += 4; } return this; }
  label(n: string): this { this.lab[n] = this.pc; return this; }
  ref(mk: (off: number) => number, n: string | number): this { this.fix.push([this.pc, mk, n]); return this.put(0); }
  done(): Uint8Array {
    for (const [pc, mk, n] of this.fix) {
      const t = typeof n === 'number' ? n : this.lab[n];
      if (t === undefined) throw new Error('label ' + n);
      this.w[(pc - this.base) / 4] = u(mk(t - pc));
    }
    return new Uint8Array(this.w.buffer);
  }
}

const CODE = 0x100000, CODESZ = 0x6000, DATA = 0x180000, RO = DATA + 0x2000, GAP = DATA + 0x3000;
// ALIAS shares P1's entry in the page map's table of code pages (vmem.rs, JIT_CODE 1024); DATA2 shares DATA's remembered-page entry (NEAR 64).
const ALIAS = CODE + 0x1000 + 1024 * 0x1000, DATA2 = DATA + 64 * 0x1000;
const RWX = { read: true, write: true, execute: true }, RW = { read: true, write: true }, R = { read: true };
const P = (k: number): number => CODE + 0x1000 * k;

function directed(): Uint8Array {
  const a = new Asm(CODE, CODESZ);
  a.put(MOVZX(21, 160), mov64(20, DATA), mov64(19, DATA + 0x1000), mov64(22, P(2)), mov64(24, P(1)), mov64(26, DATA), mov64(27, DATA + 8), mov64(23, ALIAS), mov64(28, DATA2), MOVZX(12, 0));
  a.ref(B, 'loop');
  a.at(P(0) + 0x200).label('loop');
  a.ref(BL, P(1)).put(R3(ADDX, 12, 12, 0));
  a.put(BLR(23), R3(ADDX, 12, 12, 0), LDRX(7, 28, 8), R3(ADDX, 12, 12, 7), LDRX(7, 20, 8), R3(EORX, 12, 12, 7), STRX(12, 28, 16));
  a.put(BLR(22), R3(ADDX, 12, 12, 0));
  a.ref(BL, P(3) + 0xff8).put(R3(ADDX, 12, 12, 0));
  a.put(LDURX(1, 19, -4), R3(ADDX, 12, 12, 1), STURX(12, 19, -4), LDPX(2, 3, 19, -8), R3(EORX, 12, 12, 2), STPX(3, 12, 19, -8));
  a.put(LDRX(4, 20, 8), R3(ADDX, 12, 12, 4), STRX(12, 20, 16));
  a.put(SVC0);
  // the guest rewrites word 1 of P1 (add w0, w0, #i), flushed when bit 1 of i is clear
  a.put(MOVZW(9, ADDWI(0, 0, 0) & 0xffff), MOVKW(9, ADDWI(0, 0, 0) >>> 16, 1), LSLWI(11, 21, 10), R3(ORRX & 0x7fffffff, 9, 9, 11), STRW(9, 24, 4));
  a.ref((o) => TBZ(21, 1, o), 'noflush1').put(DCCVAU(24), DSB, ICIVAU(24), DSB, ISB).label('noflush1');
  // and a word ahead in this page (movz w5, #i), flushed when bit 0 of i is clear
  a.put(MOVZW(9, MOVZW(5, 0) & 0xffff), MOVKW(9, MOVZW(5, 0) >>> 16, 1), LSLWI(11, 21, 5), R3(ORRX & 0x7fffffff, 9, 9, 11));
  const smAt = a.pc + 4 * 12;
  a.put(mov64(25, smAt), STRW(9, 25, 0));
  a.ref((o) => TBZ(21, 0, o), 'noflush0').put(DCCVAU(25), DSB, ICIVAU(25), DSB, ISB).label('noflush0');
  while (a.pc < smAt) a.put(NOP);
  a.put(MOVZW(5, 0), R3(ADDX, 12, 12, 5));
  // the probes the host aims at read-only, unmapped or page-crossing addresses
  a.put(STRX(12, 26, 0), LDRX(6, 27, 0), R3(ADDX, 12, 12, 6));
  a.put(SUBSXI(21, 21, 1)).ref((o) => BCOND(1, o), 'loop').put(BRK);
  a.at(P(1)).put(MOVZW(0, 5), ADDWI(0, 0, 1), RET);
  a.at(P(2)).put(MOVZW(0, 7), ADDWI(0, 0, 3), RET);
  a.at(P(3) + 0xff8).put(MOVZW(0, 3), NOP); // falls through into P4
  a.at(P(4)).put(ADDWI(0, 0, 1), RET);
  return a.done();
}

// A loop over three pages of straight code with forward branches and calls to leaves in a fourth page (BL, BLR, and BLR into a leaf in line),
// loads and stores in DATA (some crossing its page end), integer and FP arithmetic.
function random(seed: number): Uint8Array {
  let s = BigInt(seed) | 1n;
  const rnd = (n: number): number => { s ^= s << 13n; s &= (1n << 64n) - 1n; s ^= s >> 7n; s ^= s << 17n; s &= (1n << 64n) - 1n; return Number(s % BigInt(n)); };
  const a = new Asm(CODE, CODESZ);
  const NL = 6, leafAt = (k: number): number => CODE + 0x3000 + 0x80 * k;
  for (let k = 0; k < NL; k++) {
    a.at(leafAt(k));
    for (let j = 0; j < 1 + rnd(12); j++) a.put(R3([ADDX, SUBX, EORX, ORRX, ANDX][rnd(5)], rnd(17), rnd(17), rnd(17)));
    a.put(RET);
  }
  a.at(CODE);
  for (let r = 0; r < 16; r++) a.put(mov64(r, BigInt(rnd(1 << 30)) * BigInt(rnd(1 << 30)) + BigInt(rnd(1000))));
  a.put(MOVZX(21, 120), mov64(20, DATA), mov64(19, DATA + 0x1000), mov64(17, 0x1ff8));
  for (let d = 0; d < 8; d++) a.put(FMOVDX(d, d));
  a.label('top');
  let lab = 0;
  const pending: { name: string; at: number }[] = [];
  while (a.pc < CODE + 0x2e00) {
    for (const p of pending.filter((p) => p.at <= a.pc)) { a.label(p.name); pending.splice(pending.indexOf(p), 1); }
    const d = rnd(17), n = rnd(17), m = rnd(17), c = rnd(100);
    if (c < 30) a.put(R3([ADDX, SUBX, ADDSX, SUBSX, ANDX, ORRX, EORX][rnd(7)] & (rnd(3) ? 0xffffffff : 0x7fffffff), d, n, m, rnd(2) ? rnd(32) : 0, rnd(3)));
    else if (c < 36) a.put(R3([LSLV, LSRV, ASRV, RORV, UDIV, SDIV][rnd(6)] & (rnd(2) ? 0xffffffff : 0x7fffffff), d, n, m));
    else if (c < 40) a.put(MADD(d, n, m, rnd(17), !!rnd(2)));
    else if (c < 44) a.put(CSEL([0x9a800000, 0x9a800400, 0xda800000, 0xda800400][rnd(4)], d, n, m, rnd(14), !!rnd(2)));
    else if (c < 48) a.put(ADDXI(d, n, rnd(4096)));
    else if (c < 54) a.put(R3(ANDX, 16, rnd(16), 17), rnd(2) ? LDRXR(rnd(16), 20, 16) : STRXR(rnd(16), 20, 16));
    else if (c < 62) {
      const k = rnd(10), t = rnd(16);
      a.put([LDURX(t, 19, -rnd(8) - 1), STURX(t, 19, -rnd(8) - 1), LDPX(t, (t + 1 + rnd(15)) % 16, 19, -8), STPX(t, (t + 1 + rnd(15)) % 16, 19, -8),
        LDRX(t, 20, 8 * rnd(512)), STRX(t, 20, 8 * rnd(512)), LDRW(t, 20, 4 * rnd(1024)), STRB(t, 20, rnd(4096)), LDRSW(t, 20, 4 * rnd(1024)), STRH(t, 20, 2 * rnd(2048))][k]);
    } else if (c < 68) a.put(u(FOPS[rnd(4)] | (rnd(8) << 16) | (rnd(8) << 5) | rnd(8)));
    else if (c < 70) a.put(FMOVXD(rnd(16), rnd(8)));
    else if (c < 76) {
      const name = 'f' + lab++;
      pending.push({ name, at: a.pc + 4 * (2 + rnd(60)) });
      const k = rnd(3), cond = rnd(14), reg = rnd(16), bit = rnd(32), z = rnd(2);
      a.ref((o) => (k === 0 ? BCOND(cond, o) : k === 1 ? (z ? CBZ : CBNZ)(reg, o) : TBZ(reg, bit, o)), name);
    } else if (c < 80) a.ref(BL, leafAt(rnd(NL)));
    else if (c < 83) a.put(mov64(22, leafAt(rnd(NL))), BLR(22));
    else if (c < 87) {
      a.put(mov64(22, a.pc + 24), BLR(22));
      const over = 'o' + lab++;
      a.ref(B, over);
      for (let j = 0; j < 1 + rnd(4); j++) a.put(R3([ADDX, SUBX, EORX][rnd(3)], rnd(17), rnd(17), rnd(17)));
      a.put(RET).label(over);
    } else a.put(NOP);
  }
  for (const p of pending) a.label(p.name);
  a.put(SUBSXI(21, 21, 1)).ref((o) => BCOND(1, o), 'top').put(BRK);
  return a.done();
}

type Where = 'direct' | 'pagemap';
type Outcome = { events: string; yields: number; state: string; data: string; code: string };
const h = (b: Uint8Array): string => createHash('sha256').update(b).digest('hex').slice(0, 16);
const w32 = (ws: number[]): Uint8Array => new Uint8Array(new Uint32Array(ws).buffer);

// One run of prog: the events (yields left out: compiled code may yield at other instructions) with pc and registers, and what it leaves.
function run(core: Core, prog: Uint8Array, where: Where, budget: number, hostActs: boolean): Outcome {
  using e = core.newEngine();
  if (where === 'direct') { e.mapDirect(CODE, CODESZ, RW); e.regionSetExec(CODE, CODESZ, true); } else e.map(CODE, CODESZ, RWX);
  e.map(DATA, 0x2000, RW); e.map(RO, 0x1000, R); e.map(ALIAS, 0x1000, RWX); e.map(DATA2, 0x1000, RW);
  e.write(ALIAS, w32([MOVZW(0, 77), RET]));
  e.write(DATA2 + 8, new Uint8Array(new BigUint64Array([0x1234567n]).buffer));
  e.write(CODE, prog);
  using cpu = e.newCpu();
  const st = cpu.state;
  st.pc = BigInt(CODE);
  const events: string[] = [];
  let fix: (() => void) | null = null, yields = 0;
  const noexec = (a: number): void => (where === 'direct' ? e.regionSetExec(a, 0x1000, false) : e.protect(a, 0x1000, RW));
  const exec = (a: number): void => (where === 'direct' ? e.regionSetExec(a, 0x1000, true) : e.protect(a, 0x1000, RWX));
  for (let guard = 0; guard < 5e6; guard++) {
    const ev = budget ? cpu.run({ budget }) : cpu.run();
    if (ev.kind === 'yield') { yields++; continue; }
    const f = ev as { fault?: string; imm?: number; addr?: bigint; size?: number };
    events.push(`${ev.kind}:${f.fault ?? f.imm ?? ''}:${f.addr?.toString(16) ?? ''}:${f.size ?? ''}:pc=${st.pc.toString(16)}:x12=${st.x(12).toString(16)}:x21=${st.x(21)}:x0=${st.x(0).toString(16)}`);
    if (ev.kind === 'fault' && ev.fault === 'brk') break;
    if (ev.kind === 'syscall' && hostActs) {
      const i = Number(st.x(21));
      switch (i % 11) {
        case 1: e.write(P(1), w32([MOVZW(0, 1000 + i)])); break;
        case 2: e.write(P(1), w32([MOVZW(0, 1500 + i)])); e.codeInvalidate(P(1), 4); break;
        case 3: noexec(P(1)); fix = () => exec(P(1)); break;
        case 4: if (where !== 'direct') { e.unmap(P(1), 0x1000); e.map(P(1), 0x1000, RWX); } e.write(P(1), w32([MOVZW(0, 2000 + i), ADDWI(0, 0, 1), RET])); break;
        case 5: e.write(P(2), w32([MOVZW(0, 3000 + i)])); e.codeInvalidate(P(2), 4); break;
        case 6: e.write(P(4), w32([ADDWI(0, 0, i)])); e.codeInvalidate(P(4), 4); break;
        case 7: st.setX(26, BigInt(RO)); fix = () => st.setX(26, BigInt(DATA)); break;
        case 8: st.setX(27, BigInt(GAP - 4)); fix = () => st.setX(27, BigInt(DATA + 8)); break;
        case 9: st.setX(26, BigInt(RO - 4)); fix = () => st.setX(26, BigInt(DATA)); break;
        case 10: noexec(P(0)); fix = () => exec(P(0)); break;
      }
    } else if (ev.kind === 'fault' && fix) { fix(); fix = null; }
    else if (ev.kind !== 'syscall') { events.push('unexpected'); break; }
  }
  return { events: events.join('\n'), yields, state: h(st.save()), data: h(Buffer.concat([e.read(DATA, 0x2000), e.read(DATA2, 0x1000)])), code: h(e.read(CODE, CODESZ)) };
}

const seeds = Array.from({ length: 96 * inject('jit').soak }, (_, i) => i + 1);
const programs: [string, Uint8Array, boolean][] = [
  ['directed', directed(), true],
  ...seeds.map((s): [string, Uint8Array, boolean] => [`random ${s}`, random(s), false]),
];
const cases = programs.flatMap(([name, prog, acts]) => (['direct', 'pagemap'] as const).flatMap((where) => [0, 1, 7, 1000].map((budget) => [name, where, budget, prog, acts] as const)));

test.for(cases)('%s, %s, budget %i', async ([_name, where, budget, prog, acts], { ways }) => {
  const r = await ways.run((core) => run(core, prog, where, budget, acts));
  expect(r.interp.stats.compiled, 'the oracle way interpreted').toBe(0);
  const events = r.interp.result.events.split('\n');
  expect(events.at(-1), 'the interpreter reached the final brk').toMatch(/^fault:brk:/);
  expect(events, 'no unexpected event').not.toContain('unexpected');
  if (_name === 'directed') expect(events.filter((e) => e.startsWith('syscall:')).length, 'the directed program made its syscalls').toBe(160);
  expect(r.jit0.stats.compiled, 'the compiler compiled the program').toBeGreaterThan(0);
  expect(r.jit64.stats.compiled, 'at threshold 64 too').toBeGreaterThan(0);
  expect(r.aot.stats.aotMatched, 'installed compiled pages ran').toBeGreaterThan(0);
  for (const way of WAYS) {
    const { yields: _, ...got } = r[way].result;
    const { yields: __, ...want } = r.interp.result;
    expect(got, way).toEqual(want);
  }
});

// A bundle that does not fit the run installs nothing and the run still ends as the interpreter's: one recorded from another program (stale),
// one whose keys belong to no page (foreign), and one whose modules the host cannot instantiate. A bundle of the program with one page rewritten
// since runs the other pages' compiled code only; and one whose record for the page that was not rewritten got the key of the rewritten page
// (altered: the key matches, the words do not) runs that page interpreted, counted as a mismatch, where its code would compute the old words.
// A module that imports env.missing, which no host gives; it gets the index of a bundle (withIndex).
const MISSING_IMPORT = new Uint8Array([0, 0x61, 0x73, 0x6d, 1, 0, 0, 0, 1, 4, 1, 0x60, 0, 0, 2, 15, 1, 3, ...Buffer.from('env'), 7, ...Buffer.from('missing'), 0, 0]);
const compiled = (b: Uint8Array[]): WebAssembly.Module[] => b.map((m) => new WebAssembly.Module(m as Uint8Array<ArrayBuffer>));
// Each record's key with the lowest bit of key1 flipped.
const foreignKeys = (m: Uint8Array): Uint8Array => {
  const c = m.slice(), v = aotSection(c);
  for (let at = 40; at < v.byteLength; at += 4120) v.setUint8(at + 8, v.getUint8(at + 8) ^ 1);
  return c;
};
// The key of the one record of m set to key.
const rekeyed = (m: Uint8Array, key: string): Uint8Array => {
  const c = m.slice(), v = aotSection(c);
  v.setBigUint64(40, BigInt('0x' + key.slice(0, 16)), true);
  v.setBigUint64(48, BigInt('0x' + key.slice(16)), true);
  return c;
};
describe('bundles that do not fit', () => {
  const other = random(101);
  const rewritten = directed().slice();
  rewritten.set(w32([MOVZW(0, 9), ADDWI(0, 0, 3), RET]), P(2) - CODE);
  const variants = {
    stale: (b: Uint8Array[]): [WebAssembly.Module[], Uint8Array] => [compiled(b), other],
    foreign: (b: Uint8Array[]): [WebAssembly.Module[], Uint8Array] => [compiled(b.map(foreignKeys)), directed()],
    uninstantiable: (b: Uint8Array[]): [WebAssembly.Module[], Uint8Array] => [compiled(b.map((m) => { const v = aotSection(m); return withIndex(MISSING_IMPORT, new Uint8Array(v.buffer, v.byteOffset, v.byteLength)); })), directed()],
    rewritten: (b: Uint8Array[]): [WebAssembly.Module[], Uint8Array] => [compiled(b), rewritten],
  };
  test.for(Object.keys(variants) as (keyof typeof variants)[])('%s', async (variant, { ways }) => {
    await ways.run((core) => run(core, directed(), 'pagemap', 0, true));
    const [aot, prog] = variants[variant](packAot(ways.recorded, { maxPages: 4 }));
    const r = await ways.run((core) => run(core, prog, 'pagemap', 7, true), aot);
    if (variant === 'rewritten') expect(r.aot.stats.aotLoaded, 'the pages not rewritten ran their compiled code').toBeGreaterThan(0);
    else expect(r.aot.stats.aotLoaded, 'nothing was installed').toBe(0);
    if (variant === 'stale' || variant === 'foreign') expect(r.aot.stats.aotMatched).toBe(0);
    expect(r.aot.stats.aotMismatched).toBe(0);
    const { yields: _, ...got } = r.aot.result;
    const { yields: __, ...want } = r.interp.result;
    expect(got).toEqual(want);
  });

  test('altered', async ({ ways }) => {
    const page = BigInt(P(2));
    await ways.run((core) => run(core, rewritten, 'pagemap', 0, true));
    const newKey = ways.recorded.find((p) => p.base === page)?.key as string;
    await ways.run((core) => run(core, directed(), 'pagemap', 0, true));
    const old = ways.recorded.find((p) => p.base === page)?.key as string;
    expect(newKey && old && newKey !== old, 'the rewritten page has a key of its own').toBeTruthy();
    // One page to a module, so that a record's key can change without reordering the index.
    const bundle = packAot(ways.recorded, { maxPages: 1 }).map((m) => (aotSection(m).getBigUint64(40, true) === BigInt('0x' + old.slice(0, 16)) ? rekeyed(m, newKey) : m));
    const r = await ways.run((core) => run(core, rewritten, 'pagemap', 7, true), compiled(bundle));
    expect(r.aot.stats.aotMismatched, 'the rewritten page was compared and not entered').toBeGreaterThan(0);
    expect(r.aot.stats.aotLoaded, 'the other pages ran their compiled code').toBeGreaterThan(0);
    const { yields: _, ...got } = r.aot.result;
    const { yields: __, ...want } = r.interp.result;
    expect(got).toEqual(want);
  });
});

test('a Q pair copies whole vectors at unaligned guest addresses', async ({ ways }) => {
  const r = await ways.run((core) => {
    using e = core.newEngine();
    e.map(CODE, 4096, RWX);
    e.map(DATA, 4096, RW);
    // ldp q1, q3, [x0] and stp q1, q3, [x0, #32]
    e.write(CODE, w32([0x14000001, 0xad400c01, 0xad010c01, BRK]));
    e.write(DATA + 1, Uint8Array.from({ length: 32 }, (_, k) => k + 1));
    using cpu = e.newCpu();
    cpu.state.pc = BigInt(CODE);
    cpu.state.setX(0, BigInt(DATA + 1));
    expect(cpu.run()).toMatchObject({ kind: 'fault', fault: 'brk' });
    return e.read(DATA + 33, 32);
  });
  for (const way of WAYS) expect(r[way].result, way).toEqual(r.interp.result);
  // Each Q moves between memory and the register bank with a v128.load and a v128.store.
  expect(pageOpcodes(ways.recorded[0].code).filter(op => op === 0xfd)).toHaveLength(8);
});

describe.each([0, 1, 7, 191])('NZCV at a loop exit or a taken back edge, budget %i', (budget) => {
  let ways: Ways;
  test.beforeEach(({ ways: fixture }) => { ways = fixture; });

  const ADDSW = 0x2b000000, SUBSW = 0x6b000000;
  const UXTB = 0x200000, UXTW = 0x204000, SXTB = 0x208000, SXTH = 0x20a000;
  // X0 counts iterations. Each branch stays taken through the largest budget, then falls through to BRK.
  test.each([
    ['subs w3, w2, w0, lsr #7; b.eq', 0, R3(SUBSW, 3, 2, 0, 7, 1), 0, 128],
    ['subs x2, x2, #1; b.ne', 1, SUBSXI(2, 2, 1), 100, 100],
    ['subs x3, x2, x0, asr #1; b.cs', 2, R3(SUBSX, 3, 2, 0, 1, 2), 49, 100],
    ['adds w2, w2, #1; b.cc', 3, ADDWI(2, 2, 1) | 0x20000000, -100, 100],
    ['adds x2, x2, #1; b.mi', 4, ADDXI(2, 2, 1) | 0x20000000, -100, 100],
    ['subs w2, w2, #1; b.pl', 5, SUBSXI(2, 2, 1) & 0x7fffffff, 99, 100],
    ['adds w3, w2, w0, lsl #24; b.vs', 6, R3(ADDSW, 3, 2, 0, 24), 0x7fffffff, 128],
    ['subs x3, x2, x0, lsl #1; b.vc', 7, R3(SUBSX, 3, 2, 0, 1), -(1n << 63n) + 198n, 100],
    ['subs w3, w2, w0, uxtb #1; b.hi', 8, R3(SUBSW | UXTB, 3, 2, 0, 1), 200, 100],
    ['adds x3, x2, w0, uxtw #1; b.ls', 9, R3(ADDSX | UXTW, 3, 2, 0, 1), -200, 101],
    ['adds x3, x2, x0, lsl #56; b.ge', 10, R3(ADDSX, 3, 2, 0, 56), 0, 128],
    ['adds w3, w0, w2, sxth #1; b.lt', 11, R3(ADDSW | SXTH, 3, 0, 2, 1), 0xffce, 100],
    ['adds x3, x2, w0, sxtb #1; b.gt', 12, R3(ADDSX | SXTB, 3, 2, 0, 1), 0, 128],
    ['subs x3, x0, w2, uxtw #1; b.le', 13, R3(SUBSX | UXTW, 3, 0, 2, 1), 0x1_0000_0032, 101],
  ] as const)('%s', async (_name, cond, op, x2, iterations) => {
    const r = await ways.run((core) => {
      using e = core.newEngine();
      e.map(CODE, 4096, RWX);
      e.write(CODE, w32([ADDXI(0, 0, 1), op, BCOND(cond, -8), BRK]));
      using cpu = e.newCpu();
      cpu.state.pc = BigInt(CODE);
      cpu.state.setX(2, x2);
      cpu.state.pstate = 0xf0000000; // No add or subtract can leave both N and Z set.
      return { event: cpu.run({ budget }), iterations: cpu.state.x(0), state: cpu.state.save() };
    });
    expect(r.interp.result.event).toMatchObject(budget ? { kind: 'yield', reason: 'budget' } : { kind: 'fault', fault: 'brk' });
    expect(r.interp.result.iterations).toBe(BigInt(budget ? Math.ceil(budget / 3) : iterations));
    for (const way of WAYS) expect(r[way].result, way).toEqual(r.interp.result);
  });
});

const activation = 1 << 20;
test.for([activation - 1, activation, activation + 1, 3 * activation, 0])('a single-page loop re-enters compiled code within one run, budget %i', async (budget, { ways }) => {
  const total = 4 * activation;
  const r = await ways.run((core) => {
    using e = core.newEngine();
    e.map(CODE, 4096, RWX);
    e.map(DATA, 4096, RW);
    e.write(CODE, w32([ADDXI(0, 0, 1), STRX(0, 1, 0), SUBSXI(2, 2, 1), BCOND(1, -12), BRK]));
    using cpu = e.newCpu();
    cpu.state.pc = BigInt(CODE);
    cpu.state.setX(1, BigInt(DATA));
    cpu.state.setX(2, BigInt(total / 4));
    const event = cpu.run({ budget });
    // armu_event.ran (cpu.h) is not part of the JavaScript event.
    const raw = cpu as unknown as { core: { dv(): DataView }; event: number };
    const ran = raw.core.dv().getBigUint64(raw.event + 24, true);
    return { stop: { event, ran, state: cpu.state.save(), data: e.read(DATA, 8) }, stats: e.jitStats() };
  });
  const { stop } = r.interp.result;
  expect(stop.event).toMatchObject(budget ? { kind: 'yield', reason: 'budget' } : { kind: 'fault', fault: 'brk' });
  expect(stop.ran).toBe(BigInt(budget ? Math.ceil(budget / 4) * 4 : total));
  for (const way of WAYS) expect(r[way].result.stop, way).toEqual(stop);
  expect(r.jit0.result.stats.entries).toBeGreaterThanOrEqual(Math.floor(Number(stop.ran) / activation));
  expect(r.jit0.result.stats.insns).toBe(Number(stop.ran));
  // The page dispatcher and the guest loop each have their own loop label.
  expect(pageOpcodes(ways.recorded[0].code).filter(op => op === 0x03)).toHaveLength(2);
});

// The store to the guest's own code is where an activation of compiled code reaches its bound. With a page compiled at once, compiled code
// runs the new word in that iteration (mem.h, armu_mem_map, permits both), so only threshold 64 is compared.
test('AArch32 code rewritten where an activation ends does not take effect early', async ({ ways }) => {
  const at = Math.floor(activation / 9) + 64, total = at + 100;
  const r = await ways.run((core) => {
    using e = core.newEngine({ architecture: 'aarch32' });
    e.map(CODE, 4096, RWX);
    e.map(DATA, 4096, RW);
    // nop; cmp r2, r6; moveq r1, r4; str r3, [r1]; add r5, r5, #1; mov r1, r7; nop; subs r2, r2, #1; bne; svc 0
    e.write(CODE, w32([0xe320f000, 0xe1520006, 0x01a01004, 0xe5813000, 0xe2855001, 0xe1a01007, 0xe320f000, 0xe2522001, 0x1afffff6, 0xef000000]));
    using cpu = e.newCpu();
    const s = cpu.readAarch32();
    s.r[15] = CODE;
    s.r[1] = s.r[7] = DATA;
    s.r[2] = total;
    s.r[3] = 0xe2855c01; // add r5, r5, #256
    s.r[4] = CODE + 16;
    s.r[6] = total - at;
    cpu.writeAarch32(s);
    const event = cpu.run();
    return { event, r: [...cpu.readAarch32().r] };
  });
  expect(r.interp.result.r[5]).toBe(at + 1 + 256 * (total - at - 1));
  expect(r.jit64.result).toEqual(r.interp.result);
});

// A run without ARMU_RUN_EXACT executes at most 1024 instructions more than its budget (cpu.h, armu_cpu_run), also where compiled code
// leaves every page for another (the shared link): a loop whose every taken branch goes to the other page of two yields at least as often
// as that bound allows, on every way.
test.for([1, 7, 1000])('the budget holds across pages, budget %i', async (budget, { ways }) => {
  const a = new Asm(CODE, 0x2000);
  // P0: subs x21, x21, #1; b.eq end; b P1. P1: add x12, x12, #1; b P0
  a.put(mov64(21, 20000)).label('top').put(SUBSXI(21, 21, 1)).ref((o) => BCOND(0, o), 'end').ref(B, P(1)).label('end').put(BRK);
  a.at(P(1)).put(ADDXI(12, 12, 1)).ref(B, 'top');
  const prog = a.done();
  const yields = (core: Core, exact: boolean, b: number): number => {
    using e = core.newEngine();
    e.map(CODE, 0x2000, RWX);
    e.write(CODE, prog);
    using cpu = e.newCpu();
    cpu.state.pc = BigInt(CODE);
    let n = 0;
    for (;;) {
      const ev = cpu.run({ budget: b, exact });
      if (ev.kind !== 'yield') return n;
      n++;
    }
  };
  const r = await ways.run((core) => yields(core, false, budget));
  // the instructions of the run, to within 1000: the interpreter's exact count
  const total = 1000 * (await ways.run((core) => yields(core, true, 1000))).interp.result;
  expect(r.jit0.stats.compiled).toBeGreaterThan(0);
  for (const way of WAYS) expect(r[way].result, way).toBeGreaterThanOrEqual(Math.floor(total / (budget + 1024)) - 1);
});

test.for(['veneer', 'callee', 'unmap', 'fault', 'lr', 'store', 'self', 'protect', 'unrelated'])('short call through a veneer: %s', (change, { core }) => {
  using e = core.newEngine({ jit: { threshold: 64 } });
  e.map(CODE, 0x3000, RWX);
  e.map(DATA, 4096, RW);
  e.write(CODE, w32([BL(4096), BRK, BRK]));
  e.write(P(1), w32([B(4096)]));
  const store = change === 'store' || change === 'self';
  const op = store ? STRX(0, 1, 0) : LDRX(change === 'lr' ? 30 : 0, 1, 0);
  e.write(P(2), w32([op, RET, MOVZX(0, 42), RET]));
  e.write(DATA, w32([change === 'lr' ? CODE + 8 : 17, 0]));
  using cpu = e.newCpu();
  const s = cpu.state;
  const reset = (): void => {
    s.pc = BigInt(CODE);
    s.setX(0, 9n);
    s.setX(1, BigInt(DATA));
  };
  for (let i = 0; i < 256; i++) {
    reset();
    cpu.run();
  }
  expect(e.jitStats().pagesCompiled).toBeGreaterThan(0);
  const links = e.jitStats().links;
  reset();
  expect(cpu.run()).toMatchObject({ kind: 'fault', fault: 'brk' });
  expect(s.pc).toBe(BigInt(CODE + (change === 'lr' ? 8 : 4)));
  if (change === 'lr') expect(e.jitStats().links - links).toBe(2);
  else {
    expect(e.jitStats().links).toBe(links);
    if (store) expect(e.read(DATA, 8)).toEqual(w32([9, 0]));
    else expect(s.x(0)).toBe(17n);
  }
  const end = CODE + (change === 'lr' ? 8 : 4);
  for (const [budget, pc, count] of [[1, P(1), 1], [2, P(2), 2], [3, end, 4], [4, end, 4], [5, end, 4]]) {
    reset();
    const before = e.jitStats().insns;
    expect(cpu.run({ budget })).toMatchObject(budget === 5 ? { kind: 'fault', fault: 'brk' } : { kind: 'yield', reason: 'budget' });
    expect(e.jitStats().insns - before).toBe(count);
    expect(s.pc).toBe(BigInt(pc));
    expect(s.x(30)).toBe(BigInt(change === 'lr' && count === 4 ? end : CODE + 4));
    cpu.requestStop();
    expect(cpu.run()).toEqual({ kind: 'yield', reason: 'stop-request' });
    expect(s.pc).toBe(BigInt(pc));
  }
  reset();
  if (change === 'lr') return;
  if (change === 'unrelated') {
    for (let i = 0; i < 128; i++) {
      s.pc = BigInt(P(1));
      cpu.run();
    }
    e.map(P(3), 4096, RWX);
    e.write(P(3), w32([BRK]));
    s.pc = BigInt(P(3));
    cpu.run();
    e.write(P(3), w32([BRK]));
    reset();
    const before = e.jitStats();
    expect(cpu.run()).toMatchObject({ kind: 'fault', fault: 'brk' });
    expect(s.x(0)).toBe(17n);
    expect(e.jitStats().links).toBeGreaterThan(before.links);
    expect(e.jitStats().misses).toBe(before.misses);
    for (let round = 0; round < 5; round++) {
      if (round) {
        s.pc = BigInt(P(3));
        cpu.run();
        e.write(P(3), w32([BRK]));
      }
      for (let i = 0; i < 320; i++) {
        reset();
        cpu.run();
      }
      const hot = e.jitStats().links;
      reset();
      expect(cpu.run()).toMatchObject({ kind: 'fault', fault: 'brk' });
      expect(s.x(0)).toBe(17n);
      if (!round) expect(e.jitStats().links).toBe(hot);
    }
    expect(e.jitStats().pagesCompiled - before.pagesCompiled).toBe(2);
    return;
  }
  if (change === 'self') {
    s.setX(1, BigInt(P(1)));
    s.setX(0, BigInt(B(4104)));
    expect(cpu.run()).toMatchObject({ kind: 'fault', fault: 'brk' });
    reset();
  }
  if (change === 'veneer') e.write(P(1), w32([B(4104)]));
  if (change === 'callee') e.write(P(2), w32([MOVZX(0, 42)]));
  if (change === 'unmap' || change === 'protect') {
    if (change === 'unmap') e.unmap(P(2), 4096);
    else e.protect(P(2), 4096, RW);
    expect(cpu.run()).toMatchObject({ kind: 'fault', fault: 'fetch', addr: BigInt(P(2)) });
    return;
  }
  if (change === 'fault' || change === 'store') {
    s.setX(1, BigInt(GAP));
    expect(cpu.run()).toMatchObject({ kind: 'fault', fault: change === 'store' ? 'write' : 'read', addr: BigInt(GAP) });
    expect(s.pc).toBe(BigInt(P(2)));
    return;
  }
  expect(cpu.run()).toMatchObject({ kind: 'fault', fault: 'brk' });
  expect(s.x(0)).toBe(42n);
});

test('short call must follow LR after post-index writeback', ({ core }) => {
  using e = core.newEngine();
  e.mapDirect(CODE, 8192, RWX);
  e.write(CODE, w32([BL(4096), BRK, NOP, BRK]));
  e.write(P(1), w32([0xf84087c0, RET])); // ldr x0, [x30], #8
  using cpu = e.newCpu();
  const run = (): void => {
    cpu.state.pc = BigInt(CODE);
    expect(cpu.run()).toMatchObject({ kind: 'fault', fault: 'brk' });
    expect(cpu.state.x(30)).toBe(BigInt(CODE + 12));
    expect(cpu.state.pc).toBe(BigInt(CODE + 12));
  };
  run();
  e.jitEnable({ threshold: 0 });
  run();
  expect(e.jitStats().pagesCompiled).toBeGreaterThan(0);
});

test.for([
  ['ldrb', 0x39400020, 0xefn], ['ldrh', 0x79400020, 0xcdefn], ['ldrw', LDRW(0, 1, 0), 0x89abcdefn],
  ['sp', LDRX(0, 31, 0), 0x1234567889abcdefn], ['ldrzr', LDRX(31, 1, 0), 0x76543210n],
  ['strb', STRB(0, 1, 0), 0x89abcd10n], ['strh', STRH(0, 1, 0), 0x89ab3210n], ['strw', STRW(0, 1, 0), 0x76543210n],
  ['strzr', STRX(31, 1, 0), 0n], ['direct code', STRX(0, 1, 0), 0x76543210n],
] as const)('short call straight to a leaf: %s', ([name, op, expected], { core }) => {
  using e = core.newEngine();
  e.mapDirect(CODE, 8192, RWX);
  e.map(DATA, 8192, RW);
  e.write(CODE, w32([BL(4096), BRK]));
  e.write(P(1), w32([op, RET]));
  using cpu = e.newCpu();
  const s = cpu.state;
  const addr = name === 'direct code' ? P(1) + 32 : DATA;
  const run = (value: bigint): void => {
    e.write(DATA, w32([0x89abcdef, 0x12345678]));
    s.pc = BigInt(CODE);
    s.sp = BigInt(DATA);
    s.setX(0, value);
    s.setX(1, BigInt(name === 'sp' ? GAP : addr));
    expect(cpu.run()).toMatchObject({ kind: 'fault', fault: 'brk' });
  };
  run(1n);
  e.jitEnable({ threshold: 0 });
  run(0x76543210n);
  expect(e.jitStats()).toMatchObject({ pagesCompiled: 1, links: 0, insns: 3 });
  expect(s.sp).toBe(BigInt(DATA));
  if (name.startsWith('str') || name === 'direct code') {
    expect(e.read(addr, 8)).toEqual(w32([Number(expected), name === 'strzr' || name === 'direct code' ? 0 : 0x12345678]));
  } else expect(s.x(0)).toBe(expected);
  if (name === 'direct code') {
    run(2n);
    expect(e.read(addr, 8)).toEqual(w32([2, 0]));
    expect(e.jitStats()).toMatchObject({ pagesCompiled: 1, links: 0, insns: 6 });
  }
  if (name === 'ldrzr') {
    s.pc = BigInt(CODE);
    s.setX(1, GAP);
    expect(cpu.run()).toMatchObject({ kind: 'fault', fault: 'read', addr: BigInt(GAP) });
    expect(s.pc).toBe(BigInt(P(1)));
  }
});
