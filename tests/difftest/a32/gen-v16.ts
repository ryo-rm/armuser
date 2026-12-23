// The scalar floating-point forms that an IT block refuses, and the system-space words whose should-be-one fields are not one. Keep the v15 prefix byte-for-byte reproducible.
import type { Emit, Setup } from './gen.ts';
import type { FpInput } from './gen-vfp.ts';
import { Draws } from '../../../tools/a64spec.ts';
import { matrix } from './gen-v12.ts';

const operands: FpInput = (d, i) => {
  const random = new Draws('a32-v16|' + i);
  for (let j = 0; j < 32; ++j) d[j] = BigInt(random.bits(32)) << 32n | BigInt(random.bits(32));
  return 0;
};

// The fields of registers d, n and m of a single, and of a double with the same numbers halved.
const regs = ([d, n, m]: readonly [number, number, number]): number => (d & 1) << 22 | (n >> 1) << 16 | (d >> 1) << 12 | (n & 1) << 7 | (m & 1) << 5 | m >> 1;
const three = regs([2, 4, 6]);
const two = regs([2, 0, 4]);

export function scalarInIt(emit: Emit, data: number): void {
  const family = (name: string, words: readonly number[], setup?: Setup): void => {
    const cells = matrix();
    const count = Math.max(12, 4 + Math.ceil(224 / words.length));
    for (const w of words) emit('t-extra-' + name, w >>> 0, setup, 14, 'matrix', operands, count, 0, [], undefined, cells);
  };
  const core: Setup = r => { r[3] = 0xffff0001; };
  const base: Setup = r => { r[1] = data + 32; };
  // Half-precision data operations and VMOV with a core register raise SIGILL in any IT slot; VLDR and VSTR of a half do not.
  family('half-it-undefined', [0xee300900 | three, 0xee800900 | three, 0xeea00900 | three, 0xeeb009c0 | two, 0xeeb109c0 | two, 0xeeb40940 | two, 0xeebd09c0 | two,
    0xeeb80940 | two, 0xeeb60940 | two, 0xeeb70900, 0xeeb50940 | regs([2, 0, 0]), 0xeebe0940 | two]);
  family('half-it-mov', [0xee000910 | 3 << 12 | regs([0, 4, 0]), 0xee100910 | 3 << 12 | regs([0, 4, 0])], core);
  family('half-it-memory', [0xed910900 | regs([2, 0, 0]) | 1, 0xed810900 | regs([2, 0, 0]) | 1], base);
  // The unconditional forms of coprocessors 9 to 11 raise SIGILL in any IT slot.
  family('unconditional-it-half', [0xfe000900 | three, 0xfe800900 | three, 0xfe800940 | three, 0xfeb80940 | two, 0xfebc0940 | two, 0xfeb00a40 | two, 0xfeb00ac0 | two]);
  family('unconditional-it-single', [0xfe000a00 | three, 0xfe800a00 | three, 0xfe800a40 | three, 0xfeb80a40 | two, 0xfebc0a40 | two, 0xfebd0ac0 | two, 0xfebf0a40 | two]);
  family('unconditional-it-double', [0xfe000b00 | three, 0xfe800b00 | three, 0xfe800b40 | three, 0xfeb80b40 | two, 0xfebc0b40 | two, 0xfebe0bc0 | two]);
  // Conditional forms of the earlier extensions still execute.
  family('vfp-it', [0xee300a00 | three, 0xee300b00 | three, 0xeeb60a40 | two, 0xeeb70b40 | two, 0xeeb30a40 | two, 0xeeb20a40 | two, 0xeebd0ac0 | two]);
}

export function sbo(emit: Emit): void {
  const arm = (name: string, words: readonly number[], count = 8, next: readonly number[] = []): void => {
    for (const w of words) emit('extra-' + name, w >>> 0, undefined, 14, undefined, undefined, count, 0, next);
  };
  const thumb = (name: string, words: readonly number[], inIt = true, count = 8, next: readonly number[] = []): void => {
    const cells = matrix();
    for (const w of words) emit('t-extra-' + name, w >>> 0, undefined, 14, inIt ? 'matrix' : 'outside', undefined, count + (inIt ? 4 : 0), 0, next, undefined, inIt ? cells : undefined);
  };
  const readA = 0xe10f9000;
  const sboValues = [0, 0x10000, 0x70000, 0x80000, 0xe0000];
  arm('sys-sbo-mrs', sboValues.flatMap(v => [0xe1000000 | v | 5 << 12, 0xe1000000 | v | 0 << 12]));
  arm('undefined-sbo-mrs-spsr', [0xe1400000 | 5 << 12, 0xe1410000 | 5 << 12, 0xe14e0000 | 5 << 12]);
  arm('sys-sbo-msr', [0, 0x1000, 0x5000, 0xa000, 0xe000].flatMap(f => [1, 2, 4, 8, 12, 15].map(m => 0xe1200005 | m << 16 | f)), 12, [readA]);
  arm('sys-sbo-msr-imm', [0, 0x5000, 0xa000].flatMap(f => [4, 8, 12].flatMap(m => [0x0ff, 0x4a0, 0x8a5].map(i => 0xe3200000 | m << 16 | f | i))), 6, [readA]);
  arm('sys-sbo-hint', [0, 0x1000, 0x5000, 0xa000].flatMap(f => [0, 1, 2, 3, 4, 5, 0x10, 0x14, 0x20, 0xf0].map(i => 0xe3200000 | f | i)));
  thumb('sys-sbo-mrs', [0xf3e08200, 0xf3e18200, 0xf3e78200, 0xf3ee8200]);
  thumb('undefined-sbo-mrs-spsr', [0xf3f08200, 0xf3f58200], false);
}
