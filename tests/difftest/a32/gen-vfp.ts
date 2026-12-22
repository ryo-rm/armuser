// D18/D19/D20 and S5/S7/S9 occupy different storage. Use both sets so a size or extension-bit error is visible.
import { dataFields, fixedBoundary, registerTrials, controlTrials, halfTrials } from './gen-vfp-operands.ts';
import { transfers, predicates, pairBoundaries, flushControls } from './gen-vfp-transfers.ts';
import type { Emit, Setup } from './gen.ts';

type Triple = readonly [bigint, bigint, bigint];
function samples(double: boolean): Triple[] {
  const f = double ? 52n : 23n;
  const bias = double ? 1023n : 127n;
  const sign = double ? 1n << 63n : 1n << 31n;
  const power = (e: bigint) => (bias + e) << f;
  const one = power(0n), two = power(1n), inf = (2n * bias + 1n) << f;
  const quiet = inf | 0x293n << (f - 10n) | 0x13n;
  const signaling = inf | 0x125n << (f - 10n) | 0x25n;
  const normal = 1n << f, halfUlp = power(-f - 1n), max = inf - 1n;
  return [
    [0n, sign, 0n], [sign, 0n, sign], [one, one, 0n], [sign, 0n, inf], [one, inf, sign | inf],
    [quiet, signaling, quiet | sign], [signaling, quiet, signaling | sign], [quiet, 0n, inf],
    [one, quiet, one], [one, one, quiet], [one, one, signaling],
    [1n, 1n, 1n], [normal - 1n, normal - 1n, normal], [0n, normal, power(-1n) + 1n],
    [one, max, two], [max, max, max], [max, sign | max, max],
    [one, one, halfUlp], [one, one + 1n, halfUlp], [sign | one, sign | one, sign | halfUlp],
    // (1 + 2^-f)(1 - 2^-f) - 1 leaves a nonzero residual only when fused.
    [sign | one, one + 1n, one - 2n], [one, one + 1n, one - 2n],
    // Midpoints for narrowing to half and single, including negative ties and a value just above.
    ...[11n, ...(double ? [24n] : [])].flatMap(shift => {
      const tie = one + (1n << (f - shift));
      return [tie - 1n, tie, tie + 1n, sign | tie].map((x): Triple => [x, one, x]);
    }),
    ...[power(-1n), sign | power(-1n), one + (1n << (f - 1n)), power(31n) - 1n, power(31n), sign | power(31n),
      sign | (power(31n) + 1n), power(32n) - 1n, power(32n), 0x7fff_ffffn, 0x8000_0000n, 0xffff_ffffn,
      0x7c017e21n, 0x80000001n, power(16n), power(-24n)].map((x): Triple => [x, two, x]),
  ];
}
const singles = samples(false), doubles = samples(true);
const rows = Math.max(singles.length, doubles.length);

export type FpInput = (d: bigint[], trial: number) => number;
function operands(d: bigint[], i: number): number {
  const row = Math.floor(i / 4) % rows;
  const mode = i & 3;
  const wide = doubles[row % doubles.length], narrow = singles[row % singles.length];
  for (let j = 0; j < 3; ++j) {
    d[18 + j] = wide[j];
    d[2 + j] = d[2 + j] & 0xffff_ffffn | narrow[j] << 32n;
  }
  return mode << 22 | (i >= 4 * rows ? [1, 2, 3][row % 3] << 24 : 0) |
    (row % 8 === 0 ? 1 << 26 : 0) | (row % 9 === 0 ? 2 : 0) | (i & 15) << 28;
}

export type Both = (name: string, word: number, setup?: Setup, fp?: FpInput, count?: number, retry?: number,
  next?: readonly number[], vary?: (trial: number) => number) => void;
export function vfp(emit: Emit, data: number, v6 = true, v7 = false): void {
  const both: Both = (name, word, setup, fp, count = fp ? rows * 8 : 12, retry, next, vary) => {
    emit('v-' + name, word & 0x0fffffff, setup, word >>> 28, undefined, fp, count, retry, next,
      vary && (i => vary(i) & 0x0fffffff));
    emit('t-v-' + name, word, setup, 14, 'outside', fp, count, retry, next, vary);
  };
  function arithmetic(name: string, word: number): void {
    both(name, word, undefined, operands);
    if (!v6) return;
    const fields = dataFields(word);
    both(name + '-bank', word, undefined, registerTrials, 128, 0, [], i => fields(i));
    const [input, count] = controlTrials(singles, doubles);
    both(name + '-controls', word, undefined, input, count);
    if (name.includes('half')) {
      const [fp, n] = halfTrials(name, Boolean(word & 256));
      both(name + '-ahp', word, undefined, fp, n);
    }
  }
  for (const sz of [0, 0x100]) {
    const three = 0xee432aa4 | sz; // S5, S7, S9 or D18, D19, D20
    for (const [op, major, b6] of [
      ['mla', 0, 0], ['mls', 0, 1], ['nmls', 1, 0], ['nmla', 1, 1], ['mul', 2, 0], ['nmul', 2, 1],
      ['add', 3, 0], ['sub', 3, 1], ['div', 8, 0], ['fnms', 9, 0], ['fnma', 9, 1], ['fma', 10, 0], ['fms', 10, 1],
    ] as const) arithmetic(op, three | major << 20 | b6 << 6);
    for (const [i, name] of ['seleq', 'selvs', 'selge', 'selgt'].entries()) arithmetic(name, three | 0x10000000 | i << 20);
    for (const [i, name] of ['maxnm', 'minnm'].entries()) arithmetic(name, three | 0x10800000 | i << 6);
    const two = 0xeef02a64 | sz;
    for (const [name, field, b7] of [
      ['mov', 0, 0], ['abs', 0, 1], ['neg', 1, 0], ['sqrt', 1, 1], ['cvtb-fromhalf', 2, 0], ['cvtt-fromhalf', 2, 1],
      ['cvtb-tohalf', 3, 0], ['cvtt-tohalf', 3, 1], ['cmp', 4, 0], ['cmpe', 4, 1], ['cmp-zero', 5, 0], ['cmpe-zero', 5, 1],
      ['rintr', 6, 0], ['rintz', 6, 1], ['rintx', 7, 0], ['precision', 7, 1], ['from-uint', 8, 0], ['from-int', 8, 1],
      ['cvtr-uint', 12, 0], ['cvt-uint', 12, 1], ['cvtr-int', 13, 0], ['cvt-int', 13, 1],
    ] as const) arithmetic(name, (field === 5 ? two & ~47 : two) | field << 16 | b7 << 7);
    for (const [mode, name] of ['a', 'n', 'p', 'm'].entries()) {
      arithmetic('rint' + name, two | 0x10080000 | mode << 16);
      for (const signed of [0, 1]) arithmetic('cvt' + name, two | 0x100c0000 | mode << 16 | signed << 7);
    }
    for (const field of [10, 11, 14, 15]) for (const wide of [0, 1]) {
      for (const imm of [0, 5, wide ? 31 : 16]) {
        both('fixed', two & ~47 | field << 16 | wide << 7 | (imm >>> 1) | (imm & 1) << 5, undefined, operands);
      }
    }
    if (v6) {
      for (const field of [10, 11, 14, 15]) for (const width of [16, 32]) {
        for (let imm = 0; imm < 32; ++imm) {
          const w = two & ~47 | field << 16 | Number(width === 32) << 7 | imm >>> 1 | (imm & 1) << 5;
          both(imm > width ? 'refused-fixed' : 'fixed-boundary', w, undefined, fixedBoundary(Boolean(sz), field, width, width - imm), 12);
        }
      }
      both('all-immediates', 0xeef02a00 | sz, undefined, undefined, 256, 0, [],
        i => 0xeef02a00 | sz | (i >>> 4) << 16 | i & 15);
    }
    for (const imm of [0x00, 0x70, 0x8f, 0xff]) both('imm', 0xeef02a00 | sz | (imm >>> 4) << 16 | imm & 15);
    for (const load of [0, 1]) {
      for (const up of [0, 1]) both('mem', 0xed412a02 | up << 23 | load << 20 | sz, r => { r[1] = data + 44; });
      if (load) for (const up of [0, 1]) both('literal', 0xed5f2a02 | up << 23 | sz);
      for (const mode of [0xec800000, 0xeca00000, 0xed200000]) {
        for (const extra of sz ? [0, 1] : [0]) {
          both(extra ? 'multiple-x' : 'multiple', mode | (extra && v6 ? 0x01ea04 : 0x412a04) | load << 20 | sz | extra, r => { r[1] = data + 64; });
        }
      }
      if (sz) {
        // The legacy format's final word falls on the unmapped page. Observe both the access and writeback.
        both('x-padding-ia', (v6 ? 0xeca10b05 : 0xece12b05) | load << 20, r => { r[1] = data + 112; });
        both('x-padding-db', (v6 ? 0xed210b05 : 0xed612b05) | load << 20, r => { r[1] = data + 132; });
      }
      both(load ? 'pop' : 'push', (load ? 0xecfd2a04 : 0xed6d2a04) | sz, r => { r[13] = data + 64; });
      both('last-register', 0xedc1fa00 | load << 20 | sz, r => { r[1] = data + 4; });
      both('mem-fault', 0xedc12a00 | load << 20 | sz, r => { r[1] = data + 128; });
      both('mem-alignment', 0xedc12a00 | load << 20 | sz, r => { r[1] = data + 1; });
      if (sz) both('mem-cross', 0xedc12b00 | load << 20, r => { r[1] = data + 124; });
      both('pc-multiple', 0xeccf2a04 | load << 20 | sz);
      if (!load) both('pc-store', 0xedcf2a00 | sz);
      both('multiple-fault', 0xece12a04 | load << 20 | sz, r => { r[1] = data + 120; });
      both('pair', 0xec421a34 | load << 20 | sz);
    }
  }
  for (const read of [0, 1]) {
    both('single-word', 0xee031a90 | read << 20);
    for (const high of [0, 1]) both('double-word', 0xee031b90 | read << 20 | high << 21);
  }
  both('pair-last-singles', 0xec421a1f);
  both('pair-last-double', 0xec521b3f);
  both('pair-alias', 0xec411b30);
  both('short-vector', 0xeee11a10, (r, _mem, i) => { r[1] = ((i % 7) + 1) << 16 | (i & 3) << 20; });
  both('read-fpscr', 0xeef11a10);
  both('read-nzcv', 0xeef1fa10);
  both('write-fpscr', 0xeee11a10, (r, _mem, i) => {
    r[1] = [0, 0xffffffff, 7 << 16, 3 << 20, 1 << 19, 0x9f, 0xff00, 1 << 26, 3 << 24, 3 << 22, 0xa8000000, 0x55555555][i];
  });
  for (const selector of [0, 5, 6, 7]) both('id', 0xeef01a10 | selector << 16);
  if (v6) {
    transfers(both, data);
    predicates(emit, both, data);
    if (v7) {
      pairBoundaries(both, data);
      flushControls(both);
    }
    return;
  }
  emit('v-add-eq', 0x0e432aa4, undefined, 0, undefined, operands, 12);
  emit('t-v-add-it', 0xee432aa4, undefined, 14, 'slots-0', operands, 12);
}
