// The cryptographic and CRC32 instructions on hardware, in A32 and T32. Keep the v13 prefix byte-for-byte reproducible.
import type { Emit } from './gen.ts';
import type { FpInput } from './gen-vfp.ts';
import { matrix } from './gen-v12.ts';
import { neonThumb } from './gen-neon.ts';
import { Draws } from '../../../tools/a64spec.ts';

const edges = [0n, 0xffff_ffff_ffff_ffffn, 0x8000_0000_0000_0000n, 1n, 0x0123_4567_89ab_cdefn, 0x8080_8080_8080_8080n,
  0x5555_5555_5555_5555n, 0xaaaa_aaaa_aaaa_aaaan, 0x00ff_00ff_00ff_00ffn, 0x7f7f_7f7f_7f7f_7f7fn, 0xfedc_ba98_7654_3210n, 0x0001_0203_0405_0607n];
const random = new Draws('a32-v14');
export const trialOperands: FpInput = (d, i) => {
  for (let j = 0; j < 32; ++j) {
    d[j] = i < edges.length ? edges[(i + j) % edges.length]
      : i < 2 * edges.length ? edges[(i + 5 * j) % edges.length] ^ BigInt(j) << 8n
      : BigInt(random.bits(32)) | BigInt(random.bits(32)) << 32n;
  }
  return (i & 3) << 22 | (i & 12) << 22;
};
export const TRIALS = 30;

// D register numbers of the destination, first and second source.
export type Regs = readonly [number, number, number];
export const three: Regs[] = [[2, 4, 6], [2, 2, 6], [2, 4, 2], [2, 4, 4], [2, 2, 2], [0, 2, 4], [16, 18, 20], [30, 28, 26], [30, 30, 30], [0, 30, 16], [14, 0, 2], [31, 4, 6]];
const two: readonly [number, number][] = [[2, 4], [2, 2], [4, 2], [0, 0], [16, 18], [30, 30], [30, 16], [0, 30], [14, 2], [3, 4], [2, 5]];

export const fields = ([d, n, m]: Regs): number => (d >> 4 & 1) << 22 | (n & 15) << 16 | (d & 15) << 12 | (n >> 4 & 1) << 7 | (m >> 4 & 1) << 5 | m & 15;
const pair = ([d, m]: readonly [number, number]): number => fields([d, 0, m]);

export function crypto(emit: Emit): void {
  // An A32 form, a T32 form outside IT and, for the forms that execute, the T32 form at every IT position.
  const simd = (name: string, words: readonly number[], inIt: boolean): void => {
    for (const w of words) emit('extra-' + name, w >>> 0, undefined, 15, undefined, trialOperands, TRIALS);
    const cells = matrix();
    for (const w of words) emit('t-extra-' + name, neonThumb(w) >>> 0, undefined, 14, inIt ? 'matrix' : 'outside', trialOperands, TRIALS, 0, [], undefined, inIt ? cells : undefined);
  };

  const aes = [0xf3b00300, 0xf3b00340, 0xf3b00380, 0xf3b003c0];
  simd('aes', aes.flatMap(base => two.filter(([d, m]) => !(d & 1 || m & 1)).map(p => base | pair(p))), true);
  simd('undefined-aes', aes.flatMap(base => [
    ...two.filter(([d, m]) => d & 1 || m & 1).map(p => base | pair(p)),
    ...[1, 2, 3].map(size => base | size << 18 | pair([2, 4])),
  ]), false);

  const hash = [0xf2000c40, 0xf2100c40, 0xf2200c40, 0xf2300c40, 0xf3000c40, 0xf3100c40, 0xf3200c40];
  const unary = [0xf3b902c0, 0xf3ba0380, 0xf3ba03c0];
  simd('sha', [...hash.flatMap(base => three.filter(r => !r.some(x => x & 1)).map(r => base | fields(r))),
    ...unary.flatMap(base => two.filter(([d, m]) => !(d & 1 || m & 1)).map(p => base | pair(p)))], true);
  simd('undefined-sha', [
    ...hash.flatMap(base => [base & ~64 | fields([2, 4, 6]), base & ~64 | fields([30, 28, 26]),
      ...[[3, 4, 6], [2, 5, 6], [2, 4, 7], [31, 5, 7]].map(r => base | fields(r as unknown as Regs))]),
    0xf3300c40 | fields([2, 4, 6]), 0xf3300c40 | fields([16, 18, 20]), 0xf3300c00 | fields([2, 4, 6]),
    0xf3b90280 | pair([2, 4]),
    ...unary.flatMap(base => [0, 1, 3].map(size => base & ~(3 << 18) | size << 18 | pair([2, 4])).concat([[3, 4], [2, 5]].map(p => base | pair(p as [number, number])))),
  ], false);

  // VMULL.P64: Qd from two D registers. The Q destination must be even.
  const pmull = [[2, 4, 5], [2, 2, 3], [2, 4, 2], [2, 4, 4], [2, 3, 3], [4, 4, 4], [0, 31, 30], [30, 31, 31], [16, 17, 18], [30, 0, 1], [6, 30, 16], [14, 15, 0]] as const;
  const p64 = 0xf2a00e00;
  simd('pmull64', pmull.map(r => p64 | fields(r)), true);
  simd('undefined-pmull64', [
    ...[[3, 4, 5], [31, 4, 5]].map(r => p64 | fields(r as unknown as Regs)),
    p64 | 1 << 24 | fields([2, 4, 5]), 0xf2900e00 | fields([2, 4, 5]), 0xf2b00e00 | fields([2, 4, 5]),
  ], false);

  crc(emit);
}

function crc(emit: Emit): void {
  // Destination, accumulator, data.
  const regs: Regs[] = [[2, 1, 3], [1, 1, 3], [3, 1, 3], [2, 1, 1], [1, 1, 1], [0, 12, 14], [14, 0, 12], [13, 1, 3], [2, 13, 3], [2, 1, 13], [12, 12, 12]];
  const pc: Regs[] = [[15, 1, 3], [2, 15, 3], [2, 1, 15], [15, 15, 15]];
  const arm = (sz: number, c: number, [d, n, m]: Regs): number => 0x01000040 | sz << 21 | c << 9 | n << 16 | d << 12 | m;
  const thumb = (sz: number, c: number, [d, n, m]: Regs): number => 0xfac0f080 | c << 20 | n << 16 | d << 8 | sz << 4 | m;
  const combos = [0, 1].flatMap(c => [0, 1, 2].map(sz => [sz, c] as const));
  const its = (name: string, words: readonly number[], inIt: boolean): void => {
    const cells = matrix();
    for (const w of words) emit('t-extra-' + name, w >>> 0, undefined, 14, inIt ? 'matrix' : 'outside', undefined, 20, 0, [], undefined, inIt ? cells : undefined);
  };
  for (const [sz, c] of combos) for (const r of regs) emit('extra-crc', arm(sz, c, r), undefined, 14, undefined, undefined, 20);
  its('crc', combos.flatMap(([sz, c]) => regs.map(r => thumb(sz, c, r))), true);
  // Every condition passes and fails, with the distinct registers and with the accumulator in the destination.
  for (let cond = 0; cond < 15; ++cond) {
    for (const [sz, c] of combos) emit('extra-crc-cond', arm(sz, c, regs[cond & 1]), undefined, cond, undefined, undefined, 12);
  }
  // The processor ignores the should-be-zero bits of A32 and requires the should-be-one bits of T32.
  for (const [sz, c] of combos) for (const sbz of [0x100, 0x400, 0x800, 0xc00, 0xd00]) emit('extra-crc-sbz', arm(sz, c, regs[0]) | sbz, undefined, 14, undefined, undefined, 8);
  its('undefined-crc-sbo', combos.flatMap(([sz, c]) => [0, 1, 7, 14].map(x => thumb(sz, c, regs[0]) & ~0xf000 | x << 12)), false);
  for (const [sz, c] of combos) for (const r of pc) emit('extra-undefined-crc', arm(sz, c, r), undefined, 14, undefined, undefined, 8);
  its('undefined-crc', combos.flatMap(([sz, c]) => pc.map(r => thumb(sz, c, r))), false);
  // Size 3 is UNPREDICTABLE. The hardware executes it as a word and the engine refuses it.
  for (const c of [0, 1]) for (const r of regs.slice(0, 5)) emit('extra-refused-crc', arm(3, c, r), undefined, 14, undefined, undefined, 8);
  its('refused-crc', [0, 1].flatMap(c => regs.slice(0, 5).map(r => thumb(3, c, r))), false);
}
