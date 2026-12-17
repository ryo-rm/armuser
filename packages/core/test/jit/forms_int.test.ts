// @module-tag standard-jit
import { expect } from 'vitest';
import { wasmOps } from '../../../../tests/support/wasm_ops.ts';
import { coreTest as test } from '../fixtures.ts';
import { WAYS, firstDiff, runLoop, words, type LoopRun } from './driver.ts';

const REC = 224, OREC = 152, CHUNK = 32768;
type Kind = 'bits' | 'shift' | 'fps' | 'fpd' | 'mem';
const F: Record<string, [number, Kind]> = {};
const vbin = { bsl: 0x2e601c00, bit: 0x2ea01c00, bif: 0x2ee01c00, and: 0x0e201c00, bic: 0x0e601c00, orr: 0x0ea01c00, orn: 0x0ee01c00, eor: 0x2e201c00 };
for (const [k, w] of Object.entries(vbin)) for (const q of [0, 1]) {
  F[`${k}${q ? 16 : 8}`] = [(w | (q << 30) | (3 << 16) | (1 << 5) | 2) >>> 0, 'bits'];
  F[`${k}${q ? 16 : 8}_alias`] = [(w | (q << 30) | (1 << 16) | (1 << 5) | 1) >>> 0, 'bits'];
}
F.movi2d = [0x6f07e7e2, 'bits']; F.movi4s = [0x4f02a7e2, 'bits']; F.movi8b = [0x0f05e7e2, 'bits']; F.mvni4s = [0x6f0727e2, 'bits']; F.fmov4s = [0x4f03f602, 'bits'];
F.ushl2d = [0x6ee34442, 'shift']; F.ushld = [0x7ee34442, 'shift']; F.ushl2d_alias = [0x6ee14421, 'shift'];
for (const d of [0, 1]) for (const z of [0, 1]) for (const e of [0, 1])
  F[`fcmp${e ? 'e' : ''}${d ? 'D' : 'S'}${z ? '0' : ''}`] = [(0x1e202000 | (d << 22) | (z ? 0 : 3 << 16) | (2 << 5) | (z << 3) | (e << 4)) >>> 0, d ? 'fpd' : 'fps'];
for (const d of [0, 1]) for (const [op, o] of [['mul', 0], ['div', 1], ['add', 2], ['sub', 3]] as const) {
  F[`f${op}${d ? 'D' : 'S'}`] = [(0x1e200800 | (d << 22) | (3 << 16) | (o << 12) | (2 << 5) | 1) >>> 0, d ? 'fpd' : 'fps'];
  F[`f${op}${d ? 'D' : 'S'}_alias`] = [(0x1e200800 | (d << 22) | (1 << 16) | (o << 12) | (2 << 5) | 1) >>> 0, d ? 'fpd' : 'fps'];
}
for (const d of [0, 1]) {
  const width = d ? 'D' : 'S', size = d << 22;
  for (const [op, w] of Object.entries({ fmov: 0x1e204041, fmovi: 0x1e2e1001, fabs: 0x1e20c041, fneg: 0x1e214041, fcsel: 0x1e23bc41 }))
    F[op + width] = [w | size, 'bits'];
  for (const e of [0, 1]) F['fccmp' + width + e] = [0x1e23b445 | size | (e << 4), d ? 'fpd' : 'fps'];
  F['faddp' + width] = [0x7e30d841 | size, d ? 'fpd' : 'fps'];
}
for (const [lanes, bits] of [['2s', 0], ['4s', 0x40000000], ['2d', 0x40400000]] as const) {
  const ops: Record<string, number> = {
    faddp: 0x2e23d441, fdiv: 0x2e23fc41, fsqrt: 0x2ea1f841,
    fmax: 0x0e23f441, fmin: 0x0ea3f441, fmaxnm: 0x0e23c441, fminnm: 0x0ea3c441,
    fcmeq: 0x0e23e441, fcmge: 0x2e23e441, fcmgt: 0x2ea3e441,
    fcmeq0: 0x0ea0d841, fcmge0: 0x2ea0c841, fcmgt0: 0x0ea0c841, fcmle0: 0x2ea0d841,
  };
  if (lanes === '2d') Object.assign(ops, { fadd: 0x0e23d441, fsub: 0x0ea3d441, fmul: 0x2e23dc41 });
  else Object.assign(ops, { scvtf: 0x0e21d841, ucvtf: 0x2e21d841, fcvtzs: 0x0ea1b841 });
  for (const [op, w] of Object.entries(ops)) F[op + lanes] = [w | bits, lanes === '2d' ? 'fpd' : 'fps'];
  F['fabs' + lanes] = [0x0ea0f841 | bits, 'bits'];
  F['fneg' + lanes] = [0x2ea0f841 | bits, 'bits'];
}
for (const q of [0, 1]) {
  for (const [op, w] of Object.entries({ ext: 0x2e033841, rev64: 0x0ea00841, rev32: 0x2e600841, rev16: 0x0e201841 }))
    F[op + '_' + q] = [w | (q << 30), 'bits'];
  for (const op of [1, 2, 3, 5, 6, 7]) F['perm' + op + q] = [0x0e830841 | (op << 12) | (q << 30), 'bits'];
}
// LD2-LD4 and ST2-ST4 (opcode 8, 4, 0) at x9, with no post-index, an immediate one (Rm 31) or x10; Rt 1, 2 or 30.
for (const [n, opc] of [[4, 0], [3, 4], [2, 8]]) for (const l of [1, 0]) for (const sz of [0, 1, 2, 3]) for (const q of [0, 1]) {
  if (sz === 3 && q === 0) continue;
  for (const [pm, pre] of [['', 0x0c000000], ['i', 0x0c800000 | (31 << 16)], ['r', 0x0c800000 | (10 << 16)]] as const) {
    const rd = pm === 'r' ? 30 : pm === 'i' ? 2 : 1;
    F[`${l ? 'ld' : 'st'}${n}_${8 << sz}x${q ? 'q' : 'd'}${pm}`] = [(pre | (q << 30) | (l << 22) | (opc << 12) | (sz << 10) | (9 << 5) | rd) >>> 0, 'mem'];
  }
}

function code(w: number): Buffer {
  const c = [0x29401003, 0xd51b4403, 0xd51b4424, 0xf9400405, 0xd51b4205]; // ldp w3, w4, [x0]; msr fpcr, x3; msr fpsr, x4; ldr x5, [x0, #8]; msr nzcv, x5
  for (let k = 0; k < 8; k++) c.push((0x3dc00000 | ((1 + k) << 10) | k) >>> 0); // ldr qk, [x0, #16 (1 + k)]
  c.push(0x91024009, 0xf9406c0a); // add x9, x0, #144; ldr x10, [x0, #216]
  c.push(w);
  c.push(0xd53b4425, 0xd53b4206); // mrs x5, fpsr; mrs x6, nzcv
  for (let k = 0; k < 8; k++) c.push((0x3d800000 | (k << 10) | (1 << 5) | k) >>> 0); // str qk, [x1, #16 k]
  c.push(0xf9004025, 0xf9004426, 0xf9004829); // str x5, [x1, #128]; str x6, [x1, #136]; str x9, [x1, #144]
  c.push(0x91038000, 0x91026021, 0xf1000442); // add x0, x0, #224; add x1, x1, #152; subs x2, x2, #1
  c.push((0x54000001 | ((-c.length & 0x7ffff) << 5)) >>> 0, 0xd4200000); // b.ne loop; brk #0
  return Buffer.from(new Uint32Array(c).buffer);
}

const EDGE32 = [0, 0x80000000, 1, 0x80000001, 0x007fffff, 0x00800000, 0x80800000, 0x00800001, 0x7f7fffff, 0xff7fffff, 0x7f800000, 0xff800000, 0x7fc00000, 0xffc00001,
  0x7f800001, 0x7fbfffff, 0x3f800000, 0xbf800000, 0x3f800001, 0x00ffffff, 0x01000000, 0x1f800000, 0x5f800000, 0x33800000, 0x4effffff, 0x4f000000, 0xcf000000];
const EDGE64 = [0n, 1n << 63n, 1n, 0x000fffffffffffffn, 0x0010000000000000n, 0x8010000000000000n, 0x0010000000000001n, 0x7fefffffffffffffn, 0x7ff0000000000000n,
  0xfff0000000000000n, 0x7ff8000000000000n, 0x7ff0000000000001n, 0x3ff0000000000000n, 0xbff0000000000000n, 0x3ff0000000000001n, 0x2000000000000000n, 0x5ff0000000000000n, 0x0020000000000000n];
const FZ = 1 << 24, DN = 1 << 25, AHP = 1 << 26;
const FPCRS = [0, 0, 0, 0, FZ, DN, FZ | DN, 1 << 22, 2 << 22, 3 << 22, AHP, FZ | DN | AHP];

// Random records: operands of every class, shift amounts around the edges, equal and cancelling operands.
function random(n: number, kind: Kind, seed: number): Buffer {
  const buf = Buffer.alloc(n * REC), r = words(n * 56, seed);
  const dv = new DataView(buf.buffer, buf.byteOffset, buf.length);
  for (let c = 0; c < n; c++) {
    const o = c * REC, R = c * 56, s = r[R + 50], t = r[R + 51];
    dv.setUint32(o, FPCRS[s % FPCRS.length], true);
    const fs = (s >>> 8) & 7;
    dv.setUint32(o + 4, fs < 3 ? 16 : fs < 5 ? 0 : t & 0x0800009f, true);
    dv.setBigUint64(o + 8, BigInt(((s >>> 12) & 15) << 28), true);
    const mode = (s >>> 16) & 7;
    for (let k = 0; k < 32; k++) dv.setUint32(o + 16 + 4 * k, r[R + k], true);
    for (let k = 0; k < 16; k++) dv.setUint32(o + 144 + 4 * k, r[R + 32 + k], true);
    dv.setBigUint64(o + 216, BigInt((r[R + 48] & 0x3f) - 0x20), true);
    if (kind === 'shift') for (const L of [0, 1]) {
      const x = r[R + 49] >>> (8 * L);
      const a = mode < 4 ? ((x & 0xff) % 141) - 70 : mode < 6 ? [-128, 127, 64, -64, 63, -63, 0, 1][x & 7] : ((x & 0xff) << 24) >> 24;
      dv.setUint8(o + 64 + 8 * L, a & 0xff);
    }
    if (kind !== 'fps' && kind !== 'fpd') continue;
    const D = kind === 'fpd';
    for (const reg of [1, 2, 3]) {
      const x = r[R + 4 * reg], y = r[R + 4 * reg + 1], off = o + 16 + 16 * reg;
      if (mode < 2) continue;
      if (!D) {
        let b = (x & 0x807fffff) | ((107 + ((x >>> 23) % 41)) << 23);
        if (mode === 4 && (y & 3) === 0) b = EDGE32[(y >>> 2) % EDGE32.length];
        if (mode === 5 && y & 1) b = x & 0x80000000;
        if (mode === 6) b = (x & 0x807fffff) | ((y & 1 ? 1 : 253) << 23);
        dv.setUint32(off, b >>> 0, true);
      } else {
        let b = (BigInt(x & 0x800fffff) << 32n) | BigInt(y) | (BigInt(1003 + ((x >>> 20) % 41)) << 52n);
        if (mode === 4 && (y & 3) === 0) b = EDGE64[(y >>> 2) % EDGE64.length];
        if (mode === 5 && y & 1) b = BigInt(x & 0x80000000) << 32n;
        if (mode === 6) b = (BigInt(x & 0x800fffff) << 32n) | BigInt(y) | (BigInt(y & 1 ? 1 : 2045) << 52n);
        dv.setBigUint64(off, BigInt.asUintN(64, b), true);
      }
    }
    if (mode === 3 && t & 1) {
      buf.copy(buf, o + 64, o + 48, o + 64);
      if (t & 2) buf[o + 64 + (D ? 7 : 3)] ^= 0x80;
    }
  }
  return buf;
}

// Every pair of edge values in lane 0 of V2 and V3, under FPCR 0, FZ, DN, both and a rounding mode, with FPSR.IXC set and clear.
function directed(kind: Kind): Buffer {
  if (kind !== 'fps' && kind !== 'fpd') return Buffer.alloc(0);
  const E = kind === 'fps' ? EDGE32.map(BigInt) : EDGE64, D = kind === 'fpd';
  const recs: Buffer[] = [];
  for (const a of E) for (const b of E) for (const fpcr of [0, FZ, DN, FZ | DN, 1 << 22]) for (const fpsr of [16, 0]) for (const neg of [0n, 1n]) {
    const r = Buffer.alloc(REC);
    r.writeUInt32LE(fpcr, 0); r.writeUInt32LE(fpsr, 4);
    for (let off = 48; off < 80; off += 4) r.writeUInt32LE(0x3f800000, off);
    if (D) { r.writeBigUInt64LE(a, 48); r.writeBigUInt64LE(b ^ (neg << 63n), 64); }
    else { r.writeUInt32LE(Number(a), 48); r.writeUInt32LE(Number(b ^ (neg << 31n)), 64); }
    recs.push(r);
  }
  return Buffer.concat(recs);
}

// The records the loop wrote and the data buffers of its input records, record by record.
function records(r: LoopRun, n: number): Buffer {
  const parts: Buffer[] = [];
  for (let c = 0; c < n; c++) parts.push(r.out.subarray(c * OREC, (c + 1) * OREC), r.input.subarray(c * REC + 144, c * REC + 208));
  return Buffer.concat(parts);
}

test.for(Object.keys(F))('%s', async (name, { ways, jit }) => {
  const randomCount = 524288 * jit.soak;
  const [w, kind] = F[name];
  const seed = Object.keys(F).indexOf(name) + 1;
  const inputs = [directed(kind)];
  for (let k = 0; k * CHUNK < randomCount; k++) inputs.push(random(Math.min(CHUNK, randomCount - k * CHUNK), kind, seed + 1000 * k));
  for (const input of inputs) {
    const n = input.length / REC;
    if (n === 0) continue;
    const r = await ways.run((core) => runLoop(core, code(w), input, n, n * OREC));
    expect(r.interp.stats.compiled, 'the oracle way interpreted').toBe(0);
    expect(r.jit0.stats.compiled, 'the compiler compiled the loop').toBeGreaterThan(0);
    expect(r.jit0.stats.refused).toBe(0);
    expect(r.aot.stats.aotMatched, 'the installed compiled page ran').toBeGreaterThan(0);
    expect(ways.recorded.length, 'pages were recorded').toBeGreaterThan(0);
    const ops = wasmOps(...ways.recorded.map(page => page.code));
    if (!jit.float || kind === 'fps' || kind === 'fpd') expect(ops.float).toBe(jit.float);
    expect(ops.relaxed).toEqual([]);
    for (const page of ways.recorded) expect(page.header.wasmFloat).toBe(jit.float);
    const want = records(r.interp.result, n);
    for (const way of WAYS) {
      expect(firstDiff(records(r[way].result, n), want, OREC + 64), `${way}: the first record that differs`).toBe(-1);
      expect(r[way].result.state.equals(r.interp.result.state), `${way}: the cpu state`).toBe(true);
    }
  }
});
