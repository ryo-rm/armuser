// Half-precision floating point on hardware, scalar VFP and Advanced SIMD, in A32 and T32. Keep the v14 prefix byte-for-byte reproducible.
import type { Emit, Setup } from './gen.ts';
import type { FpInput } from './gen-vfp.ts';
import { Draws } from '../../../tools/a64spec.ts';
import { neonThumb } from './gen-neon.ts';
import { three as vectorRegs, fields, type Regs } from './gen-v14.ts';
import { matrix } from './gen-v12.ts';

// Halves that decide rounding, flushing, signalling and the special cases of every operation.
const halves = [0x0000, 0x8000, 0x3c00, 0xbc00, 0x0001, 0x8001, 0x03ff, 0x83ff, 0x0400, 0x8400, 0x7bff, 0xfbff, 0x7c00, 0xfc00, 0x7e00, 0xfe00,
  0x7c01, 0xfd55, 0x3555, 0x4248, 0x5640, 0x2e66, 0x7a00, 0x0200, 0x3800, 0x4000, 0x4400, 0xc000, 0x3bff, 0x3c01, 0x0800, 0x6400, 0x5bff, 0x7801,
  0x0402, 0x4100, 0x4500, 0x6800, 0x77ff, 0x3400, 0x4a00];
const integers = [0, 1, 0xffffffff, 0x7fffffff, 0x80000000, 0xffff, 0x10000, 0x8000, 0xffff8000, 0x7fff, 0xfff0, 0xffffffe0, 0x00007ff0, 0x00001001, 0x12345678, 0xedcba988];

// Each S register holds a half and, above it, a different half that no half-precision operation may read or keep.
function lane(i: number, k: number, high: boolean, random: Draws): number {
  if (i % 4 === 3) return random.bits(16);
  return halves[(i * (1 + k % 5 + (high ? 2 : 0)) + k * 7 + (high ? 11 : 0)) % halves.length];
}
// The control bits of FPSCR for trial i: every rounding mode with and without FZ16, DN, AHP and FZ, and the cumulative flags and flags to preserve.
const control = (i: number): number =>
  ((i & 3) << 22 | (i >> 2 & 1) << 19 | (i >> 3 & 1) << 25 | (i >> 4 & 1) << 26 | (i >> 5 & 1) << 24 | (i % 7 === 0 ? 0x9f : 0) | (i & 15) << 28) >>> 0;

const halfOperands: FpInput = (d, i) => {
  const random = new Draws('a32-v15|' + i);
  const wide = i % 8 >= 4;
  for (let j = 0; j < 32; ++j) {
    const word = (k: number): bigint => wide
      ? BigInt((integers[(i + k * 5 + j) % integers.length] ^ (i % 3 === 0 ? 0 : random.bits(i % 3 === 1 ? 4 : 16))) >>> 0)
      : BigInt((lane(i, k, false, random) | lane(i, k, true, random) << 16) >>> 0);
    d[j] = word(2 * j) | word(2 * j + 1) << 32n;
  }
  return 0;
};
const HALF_TRIALS = 64;

// The fields of S registers d, n and m.
const single = ([d, n, m]: readonly [number, number, number]): number =>
  (d & 1) << 22 | (n >> 1) << 16 | (d >> 1) << 12 | (n & 1) << 7 | (m & 1) << 5 | m >> 1;
const three: readonly (readonly [number, number, number])[] = [[2, 4, 6], [3, 5, 7], [2, 2, 6], [4, 4, 4], [31, 30, 29], [0, 17, 9], [7, 7, 2], [6, 2, 6]];
const two: readonly (readonly [number, number, number])[] = [[2, 0, 4], [3, 0, 5], [4, 0, 4], [31, 0, 30], [0, 0, 17], [5, 0, 4]];

// A word with the condition field 0 is the unconditional form with 1110.
const arm = (w: number): number => (w >>> 28 === 15 ? w : w & 0x0fffffff | 0xe0000000) >>> 0;

export function scalar(emit: Emit, data: number): void {
  // FZ16 cannot be written through ptrace: a VMSR from r10 sets FPSCR first and the form under test follows it.
  const vmsr = 0xeee1ca10;
  const both = (name: string, words: readonly number[], setup?: Setup, count = HALF_TRIALS, fp: FpInput | undefined = halfOperands): void => {
    const status: Setup = (r, mem, i, flags) => { setup?.(r, mem, i, flags); r[10] = control(i); };
    for (const w of words) emit('extra-half-' + name, vmsr, status, 14, undefined, fp, count, 0, [arm(w)]);
    for (const w of words) emit('t-extra-half-' + name, vmsr, status, 14, 'outside', fp, count, 0, [arm(w)]);
  };
  // A form that is refused or faults stops at the first instruction: no VMSR before it.
  const direct = (name: string, words: readonly number[], setup?: Setup, count = 6): void => {
    for (const w of words) emit('extra-half-' + name, arm(w), setup, w >>> 28 === 15 ? 15 : 14, undefined, halfOperands, count);
    for (const w of words) emit('t-extra-half-' + name, arm(w), setup, 14, 'outside', halfOperands, count);
  };
  const with3 = (name: string, base: number): void => both(name, three.map(r => base | single(r)));
  const with2 = (name: string, base: number): void => both(name, two.map(r => base | single(r)));
  for (const [name, base] of [['mla', 0x0e000900], ['mls', 0x0e000940], ['nmls', 0x0e100900], ['nmla', 0x0e100940], ['mul', 0x0e200900], ['nmul', 0x0e200940],
    ['add', 0x0e300900], ['sub', 0x0e300940], ['div', 0x0e800900], ['fnms', 0x0e900900], ['fnma', 0x0e900940], ['fma', 0x0ea00900], ['fms', 0x0ea00940],
    ['seleq', 0xfe000900], ['selvs', 0xfe100900], ['selge', 0xfe200900], ['selgt', 0xfe300900], ['maxnm', 0xfe800900], ['minnm', 0xfe800940]] as const) with3(name, base);
  for (const [name, base] of [['abs', 0x0eb009c0], ['neg', 0x0eb10940], ['sqrt', 0x0eb109c0], ['cmp', 0x0eb40940], ['cmpe', 0x0eb409c0],
    ['rintr', 0x0eb60940], ['rintz', 0x0eb609c0], ['rintx', 0x0eb70940], ['rinta', 0xfeb80940], ['rintn', 0xfeb90940],
    ['rintp', 0xfeba0940], ['rintm', 0xfebb0940], ['vmovx', 0xfeb00a40], ['vins', 0xfeb00ac0]] as const) with2(name, base);
  for (const [name, base] of [['cmpz', 0x0eb50940], ['cmpez', 0x0eb509c0]] as const) both(name, two.map(r => base | single([r[0], 0, 0])));
  // Integer to half, half to integer and the four directed conversions, with the sign bit of each.
  for (const [name, base] of [['cvt-from-u', 0x0eb80940], ['cvt-from-s', 0x0eb809c0], ['cvtr-u', 0x0ebc0940], ['cvtr-s', 0x0ebd0940], ['cvt-u', 0x0ebc09c0],
    ['cvt-s', 0x0ebd09c0], ['cvta-u', 0xfebc0940], ['cvta-s', 0xfebc09c0], ['cvtn-u', 0xfebd0940], ['cvtn-s', 0xfebd09c0], ['cvtp-u', 0xfebe0940],
    ['cvtp-s', 0xfebe09c0], ['cvtm-u', 0xfebf0940], ['cvtm-s', 0xfebf09c0]] as const) with2(name, base);
  // Fixed point: the 16 or 32 bit width, every fraction bit count of the encoding.
  for (const [name, base] of [['fixed-from-s', 0x0eba0940], ['fixed-from-u', 0x0ebb0940], ['fixed-to-s', 0x0ebe0940], ['fixed-to-u', 0x0ebf0940]] as const) {
    for (const wide of [0, 1]) {
      const imm = (wide ? 32 : 16) - 1;
      const words = [[0, 1], [1, 0], [5, 1], [3, 0], [imm >> 1, imm & 1], [8, 0]].map(([hi, lo]) => (base | wide << 7 | hi | lo << 5) >>> 0);
      both(name + (wide ? '-32' : '-16'), words.flatMap(w => [2, 3, 31].map(d => w | single([d, 0, 0]))));
    }
  }
  // VMOV with an eight bit constant, VMOV between a core register and a half.
  both('movi', [0x0eb00900, 0x0eb70907, 0x0ebf090f, 0x0eb30905, 0x0eb80902, 0x0ebc0908].flatMap(w => [2, 3, 30].map(d => w | single([d, 0, 0]))), undefined, 4);
  const core: Setup = r => { r[3] = 0xffff0001 | (r[2] & 0xff00); };
  both('mov-to-half', [0x0e000910 | 3 << 12 | single([0, 4, 0]), 0x0e000910 | 3 << 12 | single([0, 5, 0]), 0x0e000910 | 3 << 12 | single([0, 31, 0])], core, 8);
  both('mov-from-half', [0x0e100910 | 3 << 12 | single([0, 4, 0]), 0x0e100910 | 3 << 12 | single([0, 5, 0]), 0x0e100910 | 12 << 12 | single([0, 31, 0])], undefined, 8);
  // Conditions: every condition passes and fails.
  for (let cond = 0; cond < 15; ++cond) emit('extra-half-cond', 0x0e300900 | single([2, 4, 6]), undefined, cond, undefined, halfOperands, 12);
  for (let cond = 0; cond < 15; ++cond) emit('extra-half-cond-cmp', 0x0eb40940 | single([2, 0, 4]), undefined, cond, undefined, halfOperands, 6);

  // VLDR and VSTR of a half: offsets in both directions, the literal form, the alignment and the page edge.
  const base = (rn: number, delta: number): Setup => r => { r[rn] = data + delta; };
  for (const [name, op] of [['vldr', 0x0d100900], ['vstr', 0x0d000900]] as const) {
    for (const [u, delta, imm] of [[1, 32, 0], [1, 32, 1], [1, 32, 31], [0, 96, 1], [0, 96, 40], [1, 64, 0x12], [0, 64, 0]] as const) {
      for (const d of [2, 3]) both(name, [op | u << 23 | 1 << 16 | single([d, 0, 0]) | imm], base(1, delta), 8, halfOperands);
    }
    (name === 'vstr' ? direct : both)(name + '-pc', [op | 1 << 23 | 15 << 16 | single([2, 0, 0]) | (name === 'vstr' ? 0 : 3)], undefined, 8);
    both(name + '-sp', [op | 1 << 23 | 13 << 16 | single([3, 0, 0]) | 2], base(13, 32), 8, halfOperands);
    direct(name + '-align', [op | 1 << 23 | 1 << 16 | single([2, 0, 0])], base(1, 1));
    direct(name + '-fault', [op | 1 << 23 | 1 << 16 | single([2, 0, 0])], base(1, 128));
  }
}

// FPSCR as ptrace can set it: FZ16 only comes from a VMSR.
const ptraceOperands: FpInput = (d, i) => { halfOperands(d, i); return (control(i) & 0xfff79f9f) >>> 0; };

const even = (rs: readonly Regs[]): Regs[] => rs.filter(r => !r.some(x => x & 1));
const odd = (rs: readonly Regs[]): Regs[] => rs.filter(r => r.some(x => x & 1));

export function vector(emit: Emit): void {
  // An A32 form with condition 1111, and the T32 form at every IT position, or outside a block for the forms that IT refuses.
  const both = (name: string, words: readonly number[], count = 48, inIt = true, fp: FpInput = ptraceOperands): void => {
    for (const w of words) emit(name.startsWith('undefined-') ? 'extra-' + name + '-half-v' : 'extra-half-v-' + name, w >>> 0, undefined, 15, undefined, fp, count);
    const cells = matrix();
    for (const w of words) emit(name.startsWith('undefined-') ? 't-extra-' + name + '-half-v' : 't-extra-half-v-' + name, neonThumb(w) >>> 0, undefined, 14, inIt ? 'matrix' : 'outside', fp, count + (inIt ? 4 : 0), 0, [], undefined, inIt ? cells : undefined);
  };
  // U, opcode field, bit 4 and the operation bit of the three-register forms with sz = 1; pairwise forms have no Q form.
  const same = [['add', 0, 13, 0, 0], ['sub', 0, 13, 0, 1], ['padd', 1, 13, 0, 0], ['abd', 1, 13, 0, 1], ['mla', 0, 13, 1, 0], ['mls', 0, 13, 1, 1], ['mul', 1, 13, 1, 0],
    ['ceq', 0, 14, 0, 0], ['cge', 1, 14, 0, 0], ['cgt', 1, 14, 0, 1], ['acge', 1, 14, 1, 0], ['acgt', 1, 14, 1, 1], ['max', 0, 15, 0, 0], ['min', 0, 15, 0, 1],
    ['pmax', 1, 15, 0, 0], ['pmin', 1, 15, 0, 1], ['recps', 0, 15, 1, 0], ['rsqrts', 0, 15, 1, 1], ['fma', 0, 12, 1, 0], ['fms', 0, 12, 1, 1],
    ['maxnm', 1, 15, 1, 0], ['minnm', 1, 15, 1, 1]] as const;
  const opposite = [[0, 12, 0, 0], [0, 14, 0, 1], [0, 14, 1, 0], [1, 13, 1, 1], [0, 14, 1, 1]] as const;
  for (const [name, u, op, b4, a] of same) {
    const pairwise = name.startsWith('p');
    const base = 0xf2100000 | u << 24 | a << 21 | op << 8 | b4 << 4;
    both(name, vectorRegs.map(r => base | fields(r)));
    if (!pairwise) both(name + '-q', even(vectorRegs).map(r => base | 1 << 6 | fields(r)));
    both('undefined-' + name + '-q', odd(vectorRegs).slice(0, 4).map(r => base | 1 << 6 | fields(r)).concat(pairwise ? [base | 1 << 6 | fields([2, 4, 6])] : []), 6, false);
  }
  for (const [u, op, b4, a] of opposite) both('undefined-same', [0xf2100000 | u << 24 | a << 21 | op << 8 | b4 << 4 | fields([2, 4, 6])], 6, false);
  // By scalar: the register number is 0 to 7, the lane takes the bit M and bit 3.
  const lanes: Regs[] = [[2, 4, 3], [2, 2, 5], [0, 2, 7], [16, 18, 1], [30, 28, 0], [14, 0, 6], [4, 4, 4], [6, 8, 15]];
  for (const [name, op] of [['mla', 1], ['mls', 5], ['mul', 9]] as const) for (const q of [0, 1]) {
    const words = lanes.filter(([d, n]) => !q || !((d | n) & 1)).map(([d, n, m]) => 0xf2900040 | q << 24 | op << 8 | fields([d, n, 0]) | m & 7 | (m >> 3 & 1) << 3 | (m >> 4 & 1) << 5);
    both('scalar-' + name + (q ? '-q' : ''), words);
  }
  both('undefined-scalar', [0xf2900040 | 1 << 8 | fields([3, 4, 0]) | 1 << 24], 6, false);
  // Two registers: compare with zero, absolute value, negate, estimates, rounding and conversions, with the sizes the encoding gives.
  const misc: [number, number][] = [];
  for (const op of [8, 9, 10, 11, 12, 14, 15]) misc.push([1, op]);
  for (const op of [8, 9, 10, 11, 13, 15]) misc.push([2, op]);
  for (const op of [0, 1, 2, 3, 4, 5, 6, 7, 10, 11, 12, 13, 14, 15]) misc.push([3, op]);
  const pairs: Regs[] = [[2, 0, 4], [2, 0, 2], [4, 0, 2], [0, 0, 0], [16, 0, 18], [30, 0, 30], [30, 0, 16], [14, 0, 2], [3, 0, 4], [2, 0, 5]];
  for (const [group, op] of misc) {
    const base = 0xf3b40000 | group << 16 | op << 7;
    both('misc-' + group + '-' + op, pairs.filter(r => !((r[0] | r[2]) & 1) || true).map(r => base | fields(r)));
    both('misc-q-' + group + '-' + op, even(pairs).map(r => base | 1 << 6 | fields(r)));
  }
  both('undefined-misc', [[1, 13], [3, 8], [3, 9]].map(([g, o]) => 0xf3b40000 | g << 16 | o << 7 | fields([2, 0, 4])), 6, false);
  // Fixed point conversions of halfwords: fraction bits 1 to 16.
  for (const u of [0, 1]) for (const op of [12, 13]) for (const q of [0, 1]) {
    const words = [48, 49, 55, 58, 63].map(imm => 0xf2800010 | u << 24 | imm << 16 | op << 8 | q << 6 | fields([2, 0, 4]));
    both('fixed-' + u + '-' + op + (q ? '-q' : ''), words);
  }
  both('undefined-fixed', [32, 40, 47].map(imm => 0xf2800010 | 12 << 8 | imm << 16 | fields([2, 0, 4])), 6, false);
}

// FZ16 only reaches the guest through a VMSR, so a few forms run with each FPSCR set first.
export function vectorStatus(emit: Emit): void {
  const vmsr = 0xeee1ca10;
  const status: Setup = (r, _m, i) => { r[10] = control(i); };
  for (const [name, w] of [['add', 0xf2142006], ['mul', 0xf3142d16], ['fma', 0xf2142c16], ['recps', 0xf2142f16], ['cvt', 0xf3b70604], ['rintx', 0xf3b64484 & 0xffffffff], ['max', 0xf2142f06]] as const) {
    emit('extra-half-v-status-' + name, vmsr, status, 14, undefined, halfOperands, HALF_TRIALS, 0, [w >>> 0]);
    emit('t-extra-half-v-status-' + name, vmsr, status, 14, 'outside', halfOperands, HALF_TRIALS, 0, [neonThumb(w) >>> 0]);
  }
}

// The system space of the processor at user level: the status register, the coprocessor registers that user mode reaches, SVC with an immediate,
// the user register forms of LDM and STM, and every extension that the processor refuses.
export function systemSpace(emit: Emit, data: number): void {
  const arm = (name: string, words: readonly number[], condition = 14, count = 6, setup?: Setup, next: readonly number[] = []): void => {
    for (const w of words) emit('extra-' + name, w >>> 0, setup, condition, undefined, undefined, count, 0, next);
  };
  const thumb = (name: string, words: readonly number[], inIt = true, count = 6, setup?: Setup, next: readonly number[] = []): void => {
    const cells = matrix();
    for (const w of words) emit('t-extra-' + name, w >>> 0, setup, 14, inIt ? 'matrix' : 'outside', undefined, count + (inIt ? 4 : 0), 0, next, undefined, inIt ? cells : undefined);
  };
  const readA = 0xe10f9000;
  const readT = 0xf3ef8900;
  const registers = Array.from({ length: 15 }, (_, r) => r);

  arm('sys-mrs', registers.map(r => 0xe10f0000 | r << 12), 14, 8);
  for (let cond = 0; cond < 14; ++cond) arm('sys-mrs-cond', [0x010f5000], cond, 12);
  arm('sys-mrs-sbz', [0xe10f5001, 0xe10f5007, 0xe10f500f, 0xe10f5100, 0xe10f5400, 0xe10f5800, 0xe10f5d0f]);
  thumb('sys-mrs', registers.map(r => 0xf3ef8000 | r << 8));
  thumb('sys-mrs-sbz', [0xf3ef8040, 0xf3ef8080, 0xf3ef801f, 0xf3ef85c0, 0xf3ef8bdf]);
  arm('undefined-mrs-spsr', [0xe14f5000, 0xe14f0000]);
  arm('undefined-mrs-banked', [0xe10c5200, 0xe1085300, 0xe14c5200, 0xe10f5200]);
  thumb('undefined-mrs-spsr', [0xf3ff8500, 0xf3ff8000], false);
  thumb('undefined-mrs-banked', [0xf3ef8520, 0xf3ef8567, 0xf3ef8d20], false);
  arm('refused-mrs-pc', [0xe10ff000]);
  thumb('refused-mrs-pc', [0xf3ef8f00], false);

  for (let m = 0; m < 16; ++m) arm('sys-msr', [0xe120f005 | m << 16], 14, 24, undefined, [readA]);
  for (let cond = 0; cond < 14; ++cond) arm('sys-msr-cond', [0x0128f005 | 4 << 16], cond, 12, undefined, [readA]);
  arm('sys-msr-sbz', [0xe128f105, 0xe124f405, 0xe12cf805, 0xe12cfd05], 14, 24, undefined, [readA]);
  for (const m of [1, 2, 4, 8, 12, 15]) arm('sys-msr-imm', [0xe320f000 | m << 16 | 0x0ff, 0xe320f000 | m << 16 | 0x4ff, 0xe320f000 | m << 16 | 0x8a5, 0xe320f000 | m << 16 | 0xf55], 14, 12, undefined, [readA]);
  arm('sys-msr-hint', [0xe320f4ff, 0xe320f0a5, 0xe320f85a, 0xe320ff01]);
  for (let m = 0; m < 16; ++m) thumb('sys-msr', [0xf3858000 | m << 8], true, 12, undefined, [readT]);
  thumb('sys-msr-sbz', [0xf3858c40, 0xf3858480, 0xf385881f, 0xf38588df], true, 12, undefined, [readT]);
  arm('undefined-msr-spsr', [0xe16ff005, 0xe164f005, 0xe168f005, 0xe366f0ff, 0xe36cf0ff]);
  arm('undefined-msr-banked', [0xe120f205, 0xe128f305, 0xe168f205, 0xe12cf305]);
  thumb('undefined-msr-spsr', [0xf3958800, 0xf3958400, 0xf3958c00], false);
  thumb('undefined-msr-banked', [0xf3858820, 0xf38588f0, 0xf3858c20], false);
  arm('refused-msr-pc', [0xe12ff00f, 0xe12cf00f]);
  thumb('refused-msr-pc', [0xf38f8800, 0xf38f8c00], false);

  // The thread register that user mode writes, and the performance monitor enable, which reads as zero.
  for (const rt of registers) {
    const other = (rt + 1) % 15;
    arm('sys-tpidrurw', [0xee0d0f50 | rt << 12], 14, 8, undefined, [0xee1d0f50 | other << 12]);
    if (rt !== 13) thumb('sys-tpidrurw', [0xee0d0f50 | rt << 12], false, 8, undefined, [0xee1d0f50 | (other === 13 ? 14 : other) << 12]);
    arm('sys-pmuserenr', [0xee190f1e | rt << 12], 14, 4);
    thumb(rt === 13 ? 'sys-sp' : 'sys-pmuserenr', [0xee190f1e | rt << 12], false, 4);
  }
  const pcRegister = [0xee1d0f50, 0xee0d0f50, 0xee1d0f70, 0xee190f1e, 0xee1e0f10].map(w => w | 15 << 12);
  arm('refused-cp15-pc', [...pcRegister, 0xec53ff1e, 0xec555f1e, 0xec5f5f1e]);
  thumb('refused-cp15-pc', [...pcRegister, 0xec53ff1e, 0xec555f1e, 0xec5f5f1e], false);
  const cp15Refused = [0xee0d0f70, 0xee100f10, 0xee110f10, 0xee1d0f90, 0xee0d0f90, 0xee070f15, 0xee077f35, 0xee0e7f3e, 0xee1e0f30, 0xee0e0f10, 0xee090f1e, 0xee2d0f50, 0xec435f1e, 0xec470f1e, 0xec400f1e, 0xee000f00, 0xee100e10, 0xee000e10,
    0xee1e0e30, 0xec500e10, 0xec400e10, 0xed915f01, 0xed815f01, 0xec915f01, 0xed9f5f01, 0xed910e01];
  arm('undefined-cp15', cp15Refused, 14, 4, r => { r[1] = data; });
  thumb('undefined-cp15', cp15Refused, false, 4, r => { r[1] = data; });
  for (const cp of [0, 1, 2, 3, 4, 5, 6, 7, 8, 12, 13]) {
    const words = [0xee100010, 0xee000010, 0xec400000, 0xec500000, 0xee000000, 0xed910000, 0xed810000].map(w => w | cp << 8 | 5 << 12);
    arm('undefined-coproc', words, 14, 3, r => { r[1] = data; });
    thumb('undefined-coproc', words, false, 3, r => { r[1] = data; });
  }
  arm('undefined-coproc-nv', [0xfe100f10, 0xfe000f10, 0xfc500f1e, 0xfc400f1e, 0xfe000f00, 0xfd915f01, 0xfc815f01, 0xfe1d5f50, 0xfe100e10], 14, 3, r => { r[1] = data; });
  thumb('undefined-coproc-nv', [0xfe100f10, 0xfe000f10, 0xfc500f1e, 0xfe000f00, 0xfd915f01, 0xfe1d5f50], false, 3, r => { r[1] = data; });

  // SVC takes the number of the call from r7 whatever its immediate says.
  const close: Setup = r => { r[7] = 6; r[0] = 0xffffffff; };
  for (const imm of [1, 2, 0x80, 0xff, 0x1234, 0x123456, 0xffffff]) emit('extra-svc-imm', (0xef000000 | imm) >>> 0, close, 14, undefined, undefined, 2);
  for (let cond = 0; cond < 14; ++cond) emit('extra-svc-imm', (0x0f000000 | 0x7b) >>> 0, close, cond, undefined, undefined, 12);
  for (const imm of [1, 2, 0x80, 0xff]) emit('t-extra-svc-imm', 0xdf00 | imm, close, 14, 'outside', undefined, 2);
  thumb('svc-imm-it', [0xdf01, 0xdf7f, 0xdfff], true, 8, close);

  // LDM and STM with the S bit and no PC use the registers of user mode, which are the current ones. A load of PC is the exception return.
  const list: Setup = r => { r[1] = data + 64; r[13] = data + 64; };
  for (const pu of [0, 1, 2, 3]) for (const w of [0, 1]) for (const regs of [0x001c, 0x4004, 0x6006, 0x0003]) {
    const base = pu << 23 | w << 21 | 1 << 16 | regs;
    arm('sys-stm-user', [0xe8400000 | base], 14, 6, list);
    arm('sys-ldm-user', [0xe8500000 | base], 14, 6, list);
  }
  arm('sys-stm-user-pc', [0xe8c18014, 0xe9418014], 14, 6, list);
  arm('undefined-ldm-user-pc', [0xe8518014, 0xe8d18014, 0xe9918001, 0xe8118014].map(w => w | 0x400000), 14, 6, list);
  arm('refused-ldm-user-empty', [0xe8510000, 0xe8c10000]);

  // SWP is refused with every condition, the never condition included.
  for (const w of [0x01010092, 0x01410092]) emit('extra-undefined-swp-nv', (15 << 28 | w) >>> 0, r => { r[1] = data; }, 15, undefined, undefined, 3);

  // Extensions the processor lacks: its feature registers deny them and the encodings raise SIGILL.
  const bf16 = [0xfc000d00, 0xfc000d40, 0xfe000d00, 0xfe000d40, 0xfc300810, 0xfc300850, 0xfe300800, 0xfe300840, 0xf3b60640, 0xfc000c40, 0xfc000c50,
    0xeeb30940, 0xeef30940, 0xeeb329c4, 0xeef329c4, 0xfeb30940];
  const i8mm = [0xfc200c40, 0xfc200c50, 0xfca00c40, 0xfca00d00, 0xfca00d40, 0xfe800d00, 0xfe800d40, 0xfe800d10, 0xfe800d50];
  const fhm = [0xfc200810, 0xfc200850, 0xfca00810, 0xfca00850, 0xfe000810, 0xfe000850, 0xfe100810, 0xfe100850, 0xfc200890];
  const fcma = [0xfc800800, 0xfc800840, 0xfc900800, 0xfd800800, 0xfda00800, 0xfc200800, 0xfc200840, 0xfd200800, 0xfe000800, 0xfe000840, 0xfe200800, 0xfe800800,
    0xfc800900, 0xfc200900];
  const vjcvt = [0xeeb90bc0, 0xeeb90bc1, 0xeef90bc0];
  const refused: [string, number[]][] = [['bf16', bf16], ['i8mm', i8mm], ['fhm', fhm], ['fcma', fcma], ['vjcvt', vjcvt]];
  for (const [name, words] of refused) {
    arm('undefined-' + name, words, 14, 4);
    thumb('undefined-' + name, words.map(neonThumb), false, 4);
  }
}
