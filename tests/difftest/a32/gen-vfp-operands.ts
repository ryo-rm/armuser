// Raw IEEE operands. Each control trial keeps the operands fixed while sweeping FPSCR.
import type { FpInput } from './gen-vfp.ts';

export function field(w: number, index: number, low: number, ext: number, double: boolean): number {
  const base = double ? index & 15 : index >>> 1;
  const bit = double ? index >>> 4 : index & 1;
  return w & ~(15 << low | 1 << ext) | base << low | bit << ext;
}

export function dataFields(w: number): (i: number) => number {
  const double = Boolean(w & 256);
  const two = (w >>> 20 & 11) === 11, minor = w >>> 16 & 15;
  const unconditional = w >>> 28 === 15;
  const dstWide = two && !unconditional && minor === 7 && (w & 128) ? !double :
    double && !(two && (minor >= 12 || !unconditional && minor === 3));
  const srcWide = double && !(two && !unconditional && (minor === 8 || minor === 2));
  return i => {
    const dst = i & 31, group = i >>> 5;
    const n = group === 1 ? dst : (dst + 7) & 31;
    let m = group === 2 ? dst : group === 3 ? n : (dst + 13) & 31;
    // Cross-precision aliases in both halves of every low-bank D register.
    if (two && group >= 2) m = dstWide && !srcWide ? (2 * dst + (group & 1)) & 31 : !dstWide && srcWide ? dst >>> 1 : dst;
    let word = field(w, dst, 12, 22, dstWide);
    if (!two) word = field(word, n, 16, 7, double);
    if (!two || unconditional || minor !== 5) word = field(word, m, 0, 5, srcWide);
    return word;
  };
}

export const registerTrials: FpInput = (d, i) => {
  for (let j = 0; j < 32; ++j) d[j] = (0x40000000n + BigInt(j * 937 + i)) << 32n | (0x3f800000n + BigInt(j * 179 + i));
  return (i & 3) << 22;
};

function setOperands(d: bigint[], j: number, wide: bigint, narrow: bigint): void {
  d[18 + j] = wide;
  d[2 + j] = d[2 + j] & 0xffffffffn | narrow << 32n;
}

function exceptional(double: boolean): bigint[][] {
  const f = double ? 52n : 23n, sign = 1n << (double ? 63n : 31n);
  const inf = (double ? 2047n : 255n) << f, one = (double ? 1023n : 127n) << f;
  const rows = [[one, 1n << f, one - 1n], [one, 1n, one], [0n, inf - 1n, inf - 1n],
    [inf, 0n, inf], [one, one, 0n], [0n, one, 1n], [sign, sign, 0n]];
  for (const quiet of [0n, 1n << (f - 1n)]) {
    const p = [inf | quiet | 17n, sign | inf | quiet | 34n, inf | quiet | 51n];
    for (let a = 0; a < 3; ++a) for (let n = 0; n < 3; ++n) if (a !== n) rows.push([p[a],p[n],p[3-a-n]]);
  }
  return rows;
}

export function controlTrials(singles: readonly (readonly bigint[])[], doubles: readonly (readonly bigint[])[]): [FpInput, number] {
  const s = [...exceptional(false), ...singles], wide = [...exceptional(true), ...doubles];
  const sticky = [0,1,2,4,8,16,128,1 << 27];
  // Pair every exceptional triple with the complete rounding/FZ/DN/AHP grid.
  // Separately hold the triple and controls fixed while seeding each sticky flag.
  return [(d,i) => {
    const row = Math.floor(i / 40), variant = i % 40;
    for (let j = 0; j < 3; ++j) setOperands(d, j, wide[row % wide.length][j], s[row % s.length][j]);
    return variant < 32 ? variant << 22 : sticky[variant - 32];
  }, Math.max(s.length, wide.length) * 40];
}

function raw(double: boolean, n: number): bigint {
  const buf = new ArrayBuffer(8), v = new DataView(buf);
  if (double) { v.setFloat64(0, n); return v.getBigUint64(0); }
  v.setFloat32(0, n);
  return BigInt(v.getUint32(0));
}

export function halfTrials(name: string, double: boolean): [FpInput, number] {
  const fromHalf = name.includes('fromhalf'), top = name.startsWith('cvtt');
  const half = [0x7c00,0x7c01,0x7e00,0x7fff,0xfc00,0xfc01,0xfe00,0xffff];
  const wide = [Infinity,-Infinity,131008,-131008,131039,131040,131041,131072,-131040,-131072].map(x => raw(double,x));
  for (const n of exceptional(double).slice(-12)) wide.push(n[0]);
  return [(d,i) => {
    const j = i >>> 3;
    if (fromHalf) {
      const bits = BigInt(half[j]), source = top ? bits << 16n | 0x3555n : 0xb5550000n | bits;
      setOperands(d, 2, 0n, source);
    } else setOperands(d, 2, wide[j], wide[j] & 0xffffffffn);
    return (i & 1) << 26 | (i >>> 1 & 3) << 22;
  }, 8 * (fromHalf ? half.length : wide.length)];
}

export function fixedBoundary(double: boolean, minor: number, width: number, fraction: number): FpInput {
  const unsigned = Boolean(minor & 1), bound = 2 ** (width - Number(!unsigned));
  return (d,i) => {
    const limit = i % 6 < 3 ? (unsigned ? 0 : -bound) : bound;
    const delta = i % 3 - 1;
    const scaled = limit / 2 ** fraction;
    const bits = raw(double, scaled);
    const val = minor < 12 ? BigInt.asUintN(32,BigInt(limit + delta)) :
      i < 6 || scaled === 0 ? raw(double, (limit + delta) / 2 ** fraction) : bits + BigInt(delta);
    setOperands(d, 0, val, val & 0xffffffffn);
    return (i & 3) << 22;
  };
}
