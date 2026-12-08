// The records of the comparisons of the vector FP forms (forms_fp.test.ts, and fp_worker.ts in workerd): the forms, the guest loop of a form and its
// directed and random input records. No import of Node's: a worker with Buffer (nodejs_compat) builds the same records.
import { words } from './loop.ts';

/** The bytes of an input record and of an output record. */
export const REC = 112, OREC = 48;
const CHUNK = 65536;
const FZ = 1 << 24, DN = 1 << 25, AHP = 1 << 26, FZ16 = 1 << 19, IXC = 16;
export type Kind = 'fma' | 'fms' | 'mul' | 'add' | 'sub';
// [base word, Q, by element, kind]
export type Form = [number, number, number, Kind];
export const FORMS: Record<string, Form> = {
  fmla_e4: [0x0f801000, 1, 1, 'fma'], fmla_e2: [0x0f801000, 0, 1, 'fma'], fmls_e4: [0x0f805000, 1, 1, 'fms'], fmls_e2: [0x0f805000, 0, 1, 'fms'],
  fmla_v4: [0x0e20cc00, 1, 0, 'fma'], fmla_v2: [0x0e20cc00, 0, 0, 'fma'], fmls_v4: [0x0ea0cc00, 1, 0, 'fms'], fmls_v2: [0x0ea0cc00, 0, 0, 'fms'],
  fmul_v4: [0x2e20dc00, 1, 0, 'mul'], fmul_v2: [0x2e20dc00, 0, 0, 'mul'], fmul_e4: [0x0f809000, 1, 1, 'mul'], fmul_e2: [0x0f809000, 0, 1, 'mul'],
  fadd_v4: [0x0e20d400, 1, 0, 'add'], fadd_v2: [0x0e20d400, 0, 0, 'add'], fsub_v4: [0x0ea0d400, 1, 0, 'sub'], fsub_v2: [0x0ea0d400, 0, 0, 'sub'],
};
const enc = ([base, q, elem]: Form, d: number, n: number, m: number, idx: number): number =>
  (base | (q << 30) | (elem ? ((idx & 1) << 21) | ((idx >> 1) << 11) | ((m & 15) << 16) | ((m >> 4) << 20) : m << 16) | (n << 5) | d) >>> 0;

// alias 1: the second form writes V3 = V3 op V5; alias 2: V3 = V4 op V3.
export function code(f: Form, idx: number, alias: number): Buffer {
  const w = [0x29401003, 0xd51b4403, 0xd51b4424, // ldp w3, w4, [x0]; msr fpcr, x3; msr fpsr, x4
    0x3dc00401, 0x3dc00802, 0x3dc00c00, 0x3dc01004, 0x3dc01405, 0x3dc01803, // ldr q1, [x0, #16]; q2, #32; q0, #48; q4, #64; q5, #80; q3, #96
    enc(f, 0, 1, 2, idx), alias === 1 ? enc(f, 3, 3, 5, idx) : alias === 2 ? enc(f, 3, 4, 3, idx) : enc(f, 3, 4, 5, idx),
    0xd53b4425, // mrs x5, fpsr
    0x3d800020, 0x3d800423, 0xf9001025, // str q0, [x1]; str q3, [x1, #16]; str x5, [x1, #32]
    0x9101c000, 0x9100c021, 0xf1000442]; // add x0, x0, #112; add x1, x1, #48; subs x2, x2, #1
  w.push((0x54000001 | ((-w.length & 0x7ffff) << 5)) >>> 0, 0xd4200000); // b.ne loop; brk #0
  return Buffer.from(new Uint32Array(w).buffer);
}

const EDGE = [0, 0x80000000, 1, 0x80000001, 0x007fffff, 0x00800000, 0x80800000, 0x00800001, 0x00ffffff, 0x01000000, 0x7f7fffff, 0xff7fffff, 0x7f7ffffe,
  0x7f800000, 0xff800000, 0x7fc00000, 0xffc00001, 0x7f800001, 0x7fbfffff, 0x3f800000, 0xbf800000, 0x3f800001, 0x3f800800, 0x33800000, 0x34000000,
  0x1f800000, 0x1f800001, 0x20000000, 0x1fffffff, 0x5f800000, 0x5f7fffff, 0x3f7fffff, 0x40000000, 0xc0400000, 0x00400000, 0x3fffffff, 0x33800001, 0x3f7ffffe];
const f32 = new Float32Array(1), u32 = new Uint32Array(f32.buffer);
const fr = (b: number): number => { u32[0] = b; return f32[0]; };
const bits = (x: number): number => { f32[0] = x; return u32[0]; };
const FPCRS = [FZ, DN, FZ | DN, 1 << 22, 2 << 22, 3 << 22, AHP, FZ16, FZ | DN | AHP];

// The records: FPCR, FPSR, then n1 m1 d1 n2 m2 d2, four singles each, and two words of padding.
// The slot (0 or 12 words in), the lane and the words of n, m and d of each lane of both slots of the record at word o.
const places = (o: number): [number, number, number, number, number][] =>
  [0, 12].flatMap((slot) => [0, 1, 2, 3].map((l): [number, number, number, number, number] => [slot, l, o + 2 + slot + l, o + 6 + slot + l, o + 10 + slot + l]));
function random(n: number, kind: Kind, seed: number): Buffer {
  const fused = kind === 'fma' || kind === 'fms';
  const buf = Buffer.alloc(n * REC), r = words(n * 32, seed);
  const v = new Uint32Array(buf.buffer, buf.byteOffset, n * REC / 4);
  for (let c = 0; c < n; c++) {
    const o = c * 28, R = c * 32, s = r[R + 28], t = r[R + 29];
    v[o] = (s & 7) < 5 ? 0 : FPCRS[(s >>> 3) % FPCRS.length];
    const fs = (s >>> 8) & 15;
    v[o + 1] = fs < 10 ? IXC : fs < 12 ? IXC | (t & 0x0800009f) : t & 0x0800009f;
    // 0-3 random bits, 4-9 near one, 10-11 cancellation, 12 midpoints of FMLA, 13-15 edges among values near one
    const mode = (s >>> 12) & 15;
    for (let k = 0; k < 24; k++) {
      const x = r[R + k];
      let b = x;
      if (mode >= 4) {
        const span = mode & 1 ? 63 : 15;
        b = (x & 0x807fffff) | ((127 - (span >> 1) + ((x >>> 23) & span)) << 23);
        if (mode >= 13 && (t >>> k) & 1 && ((x >>> 28) & 3) === 0) b = EDGE[(x >>> 8) % EDGE.length];
        if (mode < 10 && (t >>> k) & 1 && ((x >>> 28) & 7) === 7) b = x & 0x80000000;
      }
      v[o + 2 + k] = b >>> 0;
    }
    if (mode === 12 && fused) {
      // x * y half a unit in the last place of the accumulator, less k^2 2^-46 of it: rounding the sum to a double first makes it a midpoint
      for (const [slot, l, nI, mI, dI] of places(o)) {
        const x = r[R + 30 + (slot ? 1 : 0)] >>> (l * 8), k = 1 + (x & 0x7f);
        // variant: 0 product and accumulator of one sign, 1 of opposite signs, 2 and 3 the same with an exact half unit
        const acc = v[dI] & 0x7fffffff, E = ((acc >>> 23) & 255) - 127, neg = x & 0x80 ? 0x80000000 : 0, vr = (t >>> (16 + 2 * l + (slot ? 8 : 0))) & 3;
        const kk = vr >= 2 ? 0 : k, opp = vr & 1 ? 0x80000000 : 0;
        v[dI] = (acc | neg) >>> 0;
        v[nI] = (bits(Math.fround(2 ** (E - 24) * (1 + kk * 2 ** -23))) ^ neg ^ opp ^ (kind === 'fms' ? 0x80000000 : 0)) >>> 0;
        v[mI] = bits(Math.fround(1 - kk * 2 ** -23));
      }
    } else if (mode >= 10 && mode <= 12) {
      // the accumulator (or Vm of FADD and FSUB) a few units in the last place from the value that cancels; for FMLA and FMLS sometimes
      // a power of two in Vm, so that the product is exact, and an accumulator that cancels it exactly
      for (const [, l, nI, mI, dI] of places(o)) {
        const x = r[R + 30] >>> (l * 8);
        const exact = fused && x & 8;
        if (exact) v[mI] = ((x & 0x10 ? 0x80000000 : 0) | ((124 + ((x >>> 5) & 7)) << 23)) >>> 0;
        const nn = fr(v[nI]), mm = fr(v[mI]);
        const p = kind === 'fma' ? -Math.fround(nn * mm) : kind === 'fms' ? Math.fround(nn * mm) : kind === 'add' ? -nn : nn;
        const pb = (bits(p) + (exact ? 0 : (x & 7) - 3)) >>> 0;
        if (kind === 'add' || kind === 'sub') v[mI] = pb; else v[dI] = pb;
      }
    }
  }
  return buf;
}

// Edge triples (pairs for the forms without an accumulator) in lane 0 with ordinary other lanes and in every lane, under FPCR 0, FZ, DN and
// both, with FPSR.IXC set and clear; the second slot negated. FMLA and FMLS take every third edge value as the accumulator.
function directed(kind: Kind): Buffer {
  const benign = [0x3fc00000, 0x3fa00000, 0x3f400000];
  const triples: number[][] = [];
  if (kind === 'fma' || kind === 'fms') { for (const a of EDGE) for (const b of EDGE) for (const c of EDGE.filter((_, i) => i % 3 === 0)) triples.push([a, b, c]); }
  else for (const a of EDGE) for (const b of EDGE) triples.push([a, b, 0x3f800000]);
  const recs: number[] = [];
  for (const [a, b, c] of triples) for (const all of [false, true]) for (const fpcr of [0, FZ, DN, FZ | DN]) for (const fpsr of [IXC, 0]) {
    recs.push(fpcr, fpsr);
    for (const slot of [0, 1]) for (const x of [a, b, c]) for (let l = 0; l < 4; l++) recs.push(all || l === 0 ? (slot ? x ^ 0x80000000 : x) >>> 0 : benign[l - 1]);
    recs.push(0, 0);
  }
  return Buffer.from(new Uint32Array(recs).buffer);
}

/**
 * The runs of a form: its directed records with each element index of a form by element and each aliasing, in chunks, then `count` random ones, each as the
 * input, the element index and the aliasing of the loop (code).
 */
export function* runs(name: string, count: number): Generator<[Buffer, number, number]> {
  const f = FORMS[name];
  const seed = Object.keys(FORMS).indexOf(name) + 1;
  const d = directed(f[3]);
  for (let idx = 0; idx < (f[2] ? 4 : 1); idx++) for (let at = 0; at < d.length; at += CHUNK * REC) yield [d.subarray(at, at + CHUNK * REC), idx, (idx + at) % 3];
  for (let k = 0; k * CHUNK < count; k++) yield [random(Math.min(CHUNK, count - k * CHUNK), f[3], seed + 100 * k), (seed + k) & 3, k % 3];
}
