// Dot product and rounding doubling multiply-accumulate on hardware, in A32 and T32 at every IT position.
import type { Emit } from './gen.ts';
import { matrix } from './gen-v12.ts';
import { neonThumb } from './gen-neon.ts';
import { trialOperands, three, fields, TRIALS, type Regs } from './gen-v14.ts';

export function dotProduct(emit: Emit): void {
  const both = (name: string, words: readonly number[]): void => {
    for (const w of words) emit('extra-' + name, w >>> 0, undefined, 15, undefined, trialOperands, TRIALS);
    const cells = matrix();
    for (const w of words) emit('t-extra-' + name, neonThumb(w) >>> 0, undefined, 14, 'matrix', trialOperands, TRIALS, 0, [], undefined, cells);
  };
  const even = (rs: Regs[]) => rs.filter(r => !r.some(x => x & 1));
  const high = (rs: Regs[]) => rs.filter(r => r.some(x => x & 1));
  const elementRegs: Regs[] = [[2, 4, 6], [2, 2, 6], [0, 2, 4], [16, 18, 5], [30, 28, 10], [14, 0, 15], [3, 4, 6], [2, 5, 6], [4, 4, 4], [30, 30, 0]];
  for (const u of [0, 1]) for (const q of [0, 1]) {
    const vector = 0xfc200d00 | u << 4 | q << 6;
    const element = 0xfe200d00 | u << 4 | q << 6;
    const ok = (rs: Regs[]) => q ? even(rs) : rs;
    both('dot', [...ok(three).map(r => vector | fields(r)),
      ...elementRegs.filter(([d, n]) => !q || !((d | n) & 1)).flatMap(([d, n, m]) => [0, 1].map(index => element | fields([d, n, 0]) | index << 5 | m & 15))]);
    if (q) both('undefined-dot', [...high(three).slice(0, 5).map(r => vector | fields(r)),
      ...elementRegs.filter(([d, n]) => (d | n) & 1).map(([d, n, m]) => element | fields([d, n, 0]) | m & 15)]);
  }
  const rdm: number[] = [];
  const bad: number[] = [];
  for (const q of [0, 1]) for (const size of [1, 2]) for (const base of [0xf3000b10, 0xf3000c10]) {
    const word = base | q << 6 | size << 20;
    rdm.push(...(q ? even(three) : three).map(r => word | fields(r)));
    if (q) bad.push(...high(three).slice(0, 4).map(r => word | fields(r)));
  }
  for (const base of [0xf3000b10, 0xf3000c10]) for (const size of [0, 3]) bad.push(base | size << 20 | fields([2, 4, 6]), base | size << 20 | 1 << 6 | fields([2, 4, 6]));
  both('rdm', rdm);
  both('undefined-rdm', bad);
  const scalar: number[] = [];
  const scalarBad: number[] = [];
  for (const q of [0, 1]) for (const size of [1, 2]) for (const base of [0xf2800e40, 0xf2800f40]) {
    const word = base | q << 24 | size << 20;
    // Vm is a D register: 0 to 7 with halfwords, 0 to 15 with words. The lane index takes bit 3 and the M bit with halfwords, and the M bit with words.
    for (const [d, n, m] of [[2, 4, 3], [2, 2, 5], [0, 2, 7], [16, 18, 1], [30, 28, 0], [14, 0, 6], [4, 4, 4], [6, 8, 15],
      [2, 4, 19], [2, 2, 29], [0, 2, 24], [16, 18, 31], [30, 28, 16], [14, 0, 21], [4, 4, 20], [6, 8, 27]] as Regs[]) {
      const lane = size === 1 ? m & 7 : m & 15;
      if (!q || !((d | n) & 1)) scalar.push(word | fields([d, n, 0]) | lane | (size === 1 ? (m >> 4 & 1) << 5 | (m >> 3 & 1) << 3 : (m >> 4 & 1) << 5));
    }
    if (q) scalarBad.push(word | fields([3, 4, 0]) | 1, word | fields([2, 5, 0]) | 1);
  }
  scalarBad.push(0xf2800e40 | fields([2, 4, 0]) | 1);
  both('rdm-scalar', scalar);
  both('undefined-rdm-scalar', scalarBad);
}
