// Sequences of two to eight instructions that end in a stop, so that the state kept across them is observed.
import type { Emit, Setup } from './gen.ts';
import { destination, itMask } from './gen-v13.ts';
import { Draws } from '../../../tools/a64spec.ts';

const MAX = 8;
const imm8 = [0, 1, 0x7f, 0x81, 0xff];

// A32 words with an explicit condition.
const a = {
  dpi: (c: number, op: number, s: number, rn: number, rd: number, imm: number, rot = 0): number =>
    (c << 28 | 1 << 25 | op << 21 | s << 20 | rn << 16 | rd << 12 | rot << 8 | imm) >>> 0,
  dpr: (c: number, op: number, s: number, rn: number, rd: number, rm: number, kind = 0, amount = 0): number =>
    (c << 28 | op << 21 | s << 20 | rn << 16 | rd << 12 | amount << 7 | kind << 5 | rm) >>> 0,
  mem: (c: number, load: number, byte: number, p: number, u: number, w: number, rn: number, rd: number, imm: number): number =>
    (c << 28 | 0x04000000 | p << 24 | u << 23 | byte << 22 | w << 21 | load << 20 | rn << 16 | rd << 12 | imm) >>> 0,
  half: (c: number, load: number, p: number, u: number, w: number, rn: number, rd: number, off: number): number =>
    (c << 28 | 0x004000b0 | p << 24 | u << 23 | w << 21 | load << 20 | rn << 16 | rd << 12 | (off >> 4) << 8 | off & 15) >>> 0,
  block: (c: number, load: number, p: number, u: number, w: number, rn: number, list: number): number =>
    (c << 28 | 0x08000000 | p << 24 | u << 23 | w << 21 | load << 20 | rn << 16 | list) >>> 0,
  b: (c: number, link: number, imm: number): number => (c << 28 | 0x0a000000 | link << 24 | imm & 0xffffff) >>> 0,
  bx: (c: number, link: number, rm: number): number => (c << 28 | 0x012fff10 | link << 5 | rm) >>> 0,
};

// Thumb words, wide ones with the first halfword on top.
const t = {
  imm: (op: number, rd: number, i: number): number => op | rd << 8 | i,
  reg3: (op: number, rd: number, rn: number, rm: number): number => op | rm << 6 | rn << 3 | rd,
  alu: (op: number, rd: number, rm: number): number => 0x4000 | op << 6 | rm << 3 | rd,
  shift: (op: number, rd: number, rm: number, n: number): number => op << 11 | n << 6 | rm << 3 | rd,
  word: (op: number, rt: number, rn: number, n: number): number => op | n << 6 | rn << 3 | rt,
  it: (cond: number, mask: number): number => 0xbf00 | cond << 4 | mask,
};

export function sequences(emit: Emit, data: number): void {
  const setup: Setup = (r, mem, i) => {
    r[4] = r[9] = data + 48;
    r[5] = r[8] = data + 64;
    r[13] = data + 112;
    r[10] = 4;
    r[6] = i & 1 ? 0 : 5;
    r[12] = r[14] = destination(i >> 1 | i << 1);
    mem[2] = mem[20] = data + 32;
    mem[28] = mem[29] = destination(i >> 1 | i << 1);
  };
  const stream = (family: string) => {
    const rng = new Draws('a32-v13-seq|' + family);
    const below = (n: number): number => rng.bits(16) % n;
    return { below, pick: <T>(xs: readonly T[]): T => xs[below(xs.length)] };
  };
  const armSeq = (family: string, words: readonly number[]): void => {
    if (words.length < 2 || words.length > MAX) throw new Error('bad sequence length');
    emit('extra-seq-' + family, (words[0] & 0x0fffffff) >>> 0, setup, words[0] >>> 28, undefined, undefined, 8, 0, words.slice(1));
  };
  const thumbSeq = (family: string, words: readonly number[]): void => {
    if (words.length < 2 || words.length > MAX) throw new Error('bad sequence length');
    emit('t-extra-seq-' + family, words[0], setup, 14, 'outside', undefined, 8, 0, words.slice(1));
  };

  // A32.
  {
    const { below, pick } = stream('a32');
    const lo = [0, 1, 2, 3, 7, 11];
    const cond = (): number => below(15);
    const setter = (c: number): number => pick([
      () => a.dpr(c, 10, 1, 1, 0, 2), () => a.dpi(c, 10, 1, 1, 0, pick(imm8)), () => a.dpr(c, 11, 1, 2, 0, 3), () => a.dpr(c, 8, 1, 1, 0, 2),
      () => a.dpi(c, 9, 1, 1, 0, pick(imm8)), () => a.dpr(c, 4, 1, 1, 0, 2), () => a.dpr(c, 2, 1, 1, 3, 2), () => a.dpr(c, 13, 1, 0, 0, 2, 0, 1),
      () => a.dpi(c, 3, 1, 1, 0, 0), () => a.dpr(c, 5, 1, 1, 0, 2), () => a.dpr(c, 6, 1, 1, 0, 2), () => a.dpr(c, 0, 1, 1, 7, 2),
    ])();
    const alu = (c: number): number => pick([
      () => a.dpi(c, 4, 0, 1, pick(lo), pick(imm8)), () => a.dpi(c, 2, 0, 2, pick(lo), pick(imm8)), () => a.dpi(c, 13, 0, 0, pick(lo), pick(imm8)),
      () => a.dpr(c, 15, 0, 0, pick(lo), 2), () => a.dpr(c, 12, 0, 1, pick(lo), 2), () => a.dpr(c, 1, 0, 2, pick(lo), 3),
      () => a.dpr(c, 4, 0, 1, 11, 2, 0, 2), () => a.dpi(c, 5, 0, 0, pick(lo), 0), () => a.dpi(c, 6, 0, 1, pick(lo), 0), () => a.dpr(c, 3, 0, 1, pick(lo), 2),
    ])();
    const access = (c: number): number => {
      const base = pick([8, 9]);
      const off = pick([0, 4, 8, 12, 16, 20]);
      const u = below(2);
      return pick([
        () => a.mem(c, 1, 0, 1, u, 0, base, pick(lo), off), () => a.mem(c, 0, 0, 1, u, 0, base, pick(lo), off),
        () => a.mem(c, 1, 1, 1, u, 0, base, pick(lo), off + 1), () => a.mem(c, 0, 1, 1, u, 0, base, pick(lo), off + 3),
        () => a.half(c, 1, 1, u, 0, base, pick(lo), off + 2), () => a.half(c, 0, 1, u, 0, base, pick(lo), off),
      ])();
    };
    const filler = (c: number): number => (below(3) === 0 ? access(c) : alu(c));

    for (let length = 2; length <= MAX; ++length) {
      for (let k = 0; k < 6; ++k) {
        const words = [setter(14)];
        while (words.length < length) words.push(below(5) === 0 ? setter(cond()) : alu(cond()));
        armSeq('flags', words);
      }
    }

    // A store followed by a load of the same address, whole, partial and across widths.
    for (const base of [8, 9]) for (const off of [0, 4, 8, 12]) {
      const store = [
        a.mem(14, 0, 0, 1, 1, 0, base, 1, off), a.mem(14, 0, 1, 1, 1, 0, base, 1, off + 1), a.half(14, 0, 1, 1, 0, base, 1, off + 2),
        a.block(14, 0, 0, 1, 0, base, 0x0006), a.mem(14, 0, 0, 1, 1, 1, base, 2, off),
      ];
      const load = [
        a.mem(14, 1, 0, 1, 1, 0, base, 3, off), a.mem(14, 1, 1, 1, 1, 0, base, 3, off + 1), a.half(14, 1, 1, 1, 0, base, 3, off + 2),
        a.block(14, 1, 0, 1, 0, base, 0x0c00), a.mem(14, 1, 0, 1, 1, 0, base, 3, off),
      ];
      const s = pick(store), l = pick(load);
      armSeq('store-load', [s, l]);
      armSeq('store-load', [s, alu(14), l]);
      armSeq('store-load', [setter(14), a.dpr(pick([0, 1, 11]), 4, 0, 3, 3, 3), s, filler(14), filler(14), l, alu(14)]);
    }

    // Write the base, then use it with and without writeback.
    const use = (rn: number): number[] => [
      a.mem(14, 1, 0, 1, 1, 1, rn, 0, 4), a.mem(14, 0, 0, 0, 1, 0, rn, 1, 4), a.block(14, 1, 0, 1, 1, rn, 0x0003),
      a.block(14, 0, 1, 0, 1, rn, 0x000c), a.mem(14, 1, 1, 1, 0, 0, rn, 2, 1), a.half(14, 1, 1, 1, 0, rn, 2, 2),
    ];
    for (const rn of [7, 8, 11]) {
      for (const move of [a.dpr(14, 13, 0, 0, rn, 9), a.dpi(14, 4, 0, 8, rn, 8), a.dpi(14, 2, 0, 9, rn, 4), a.mem(14, 1, 0, 1, 1, 0, 8, rn, 16)]) {
        for (const u of use(rn)) armSeq('base', [move, u, ...(below(2) === 0 ? [use(rn)[below(6)]] : []), alu(14)]);
      }
    }

    // PC as an operand at each position in the sequence.
    const reads = [
      (c: number) => a.dpr(c, 13, 0, 0, 3, 15), (c: number) => a.dpi(c, 4, 0, 15, 2, pick([0, 4, 8, 0x40]), 0), (c: number) => a.dpi(c, 2, 0, 15, 1, 8),
      (c: number) => a.mem(c, 1, 0, 1, 1, 0, 15, 0, pick([0, 4, 8, 12, 16, 20, 24])), (c: number) => a.dpr(c, 4, 0, 15, 7, 10),
      (c: number) => a.mem(c, 1, 0, 1, 1, 0, 15, 3, 32), (c: number) => a.dpr(c, 8, 1, 15, 0, 2),
    ];
    for (let position = 0; position < 6; ++position) {
      for (const read of reads) {
        const words = [];
        for (let k = 0; k < position; ++k) words.push(filler(14));
        words.push(read(pick([14, 14, 0, 1])));
        words.push(alu(14));
        if (below(2) === 0) words.push(read(14));
        armSeq('pc', words);
      }
    }

    // A taken or not taken branch within the page, last.
    const branches = (): number[] => [
      a.b(pick([14, 0, 1, 2, 3, 10, 11]), 0, pick([0, 3, 0x10, 0xfffff0])), a.b(pick([14, 0, 1, 11, 12]), 1, pick([0, 5, 0xfffff0])),
      a.bx(pick([14, 0, 1]), 0, pick([12, 14])), a.bx(pick([14, 1]), 1, 12), a.mem(pick([14, 0, 1]), 1, 0, 1, 1, 0, 13, 15, 4),
      a.dpr(pick([14, 1]), 13, 0, 0, 15, 14),
    ];
    for (let length = 2; length <= MAX; ++length) for (const branch of branches()) {
      const words = [setter(14)];
      while (words.length < length - 1) words.push(filler(cond()));
      words.push(branch);
      armSeq('branch', words);
    }

    for (let k = 0; k < 40; ++k) {
      const words = [];
      const length = 2 + below(MAX - 1);
      while (words.length < length) words.push(pick([() => setter(cond()), () => alu(cond()), () => access(cond()), () => reads[below(reads.length)](cond())])());
      armSeq('mixed', words);
    }
  }

  // Thumb.
  {
    const { below, pick } = stream('thumb');
    const lo = [0, 1, 2, 3, 7];
    const flagged = (): number => pick([
      () => t.imm(0x2800, pick([1, 2]), pick(imm8)), () => t.alu(10, 1, 2), () => t.alu(11, 2, 3), () => t.alu(8, 1, 2), () => t.reg3(0x1800, pick(lo), 1, 2),
      () => t.reg3(0x1a00, pick(lo), 1, 2), () => t.imm(0x3000, pick([1, 2, 3]), pick(imm8)), () => t.alu(0, 1, 2), () => t.alu(1, 2, 3), () => t.alu(5, 1, 2),
      () => t.alu(6, 2, 3), () => t.shift(0, pick(lo), 1, pick([0, 1, 31])), () => t.alu(9, 0, 1), () => 0xf0110081, () => 0xf1b10081, () => 0xf1110081,
    ])();
    const plain = (): number => pick([
      () => t.imm(0x2000, pick(lo), pick(imm8)), () => t.reg3(0x1c00, pick(lo), 1, pick([0, 1, 7])), () => t.alu(12, pick(lo), 2), () => t.alu(15, pick(lo), 3),
      () => t.alu(14, 1, 2), () => 0x4411, () => 0x4688, () => 0xb208, () => 0xf0410081, () => 0xf1010081, () => 0xf2010003, () => 0xf0810081, () => 0xf04f0a00,
    ])();
    const access = (): number => {
      const base = pick([4, 5]);
      const n = pick([0, 1, 2, 3, 4]);
      return pick([
        () => t.word(0x6800, pick(lo), base, n), () => t.word(0x6000, pick(lo), base, n), () => t.word(0x7800, pick(lo), base, n), () => t.word(0x7000, pick(lo), base, n),
        () => t.word(0x8800, pick(lo), base, n), () => t.word(0x8000, pick(lo), base, n),         () => 0xf8d50004 | pick([0, 4, 8]), () => 0xf8c50004 | pick([0, 4, 8]) | (below(2) << 12),
      ])();
    };
    const filler = (): number => (below(3) === 0 ? access() : below(3) === 0 ? flagged() : plain());

    // Inside IT, narrow data forms do not set flags and the rest read the flags the block itself changes.
    const inside = (): number => pick([
      () => t.imm(0x2000, pick(lo), pick(imm8)), () => t.reg3(0x1800, pick([0, 3]), 1, 2), () => t.imm(0x3000, pick([0, 3]), 1), () => t.alu(4, 0, 2),
      () => t.imm(0x2800, 2, pick(imm8)), () => t.alu(10, 1, 2), () => 0x4411, () => t.word(0x6800, 0, 4, 1), () => t.word(0x6000, 1, 5, 2), () => t.word(0x7800, 3, 5, 3),
      () => 0xf2010003, () => 0xf1010081, () => 0x4678, () => t.alu(15, 3, 1),
    ])();
    const block = (cond: number, length: number): number[] => {
      let pattern = '';
      for (let k = 1; k < length; ++k) pattern += below(2) === 0 ? 't' : 'e';
      const words = [t.it(cond, itMask(cond, pattern))];
      for (let k = 0; k < length; ++k) words.push(inside());
      return words;
    };
    const itCond = (): number => below(14);

    for (let length = 2; length <= MAX; ++length) {
      for (let k = 0; k < 6; ++k) {
        const words = [flagged()];
        while (words.length < length) {
          const room = length - words.length;
          if (room >= 2 && below(2) === 0) words.push(...block(itCond(), Math.min(room - 1, 1 + below(4))));
          else words.push(below(3) === 0 ? flagged() : plain());
        }
        thumbSeq('flags', words.slice(0, length));
      }
    }

    // A store followed by a load of the same address.
    for (const base of [4, 5]) for (const n of [0, 1, 2, 3]) {
      const stores = [t.word(0x6000, 1, base, n), t.word(0x7000, 1, base, n * 4 + 1), t.word(0x8000, 1, base, n * 2), 0xf8c50000 | n * 4 | 1 << 12];
      const loads = [t.word(0x6800, 3, base, n), t.word(0x7800, 3, base, n * 4 + 1), t.word(0x8800, 3, base, n * 2 + 1), 0xf8d50000 | n * 4 | 3 << 12];
      const s = pick(stores), l = pick(loads);
      thumbSeq('store-load', [s, l]);
      thumbSeq('store-load', [s, plain(), l]);
      thumbSeq('store-load', [flagged(), s, filler(), filler(), l, plain(), filler()]);
    }

    // Write the base, then use it.
    for (const rn of [4, 5]) {
      const uses = [t.word(0x6800, 0, rn, 1), 0xc000 | rn << 8 | 3, 0xc800 | rn << 8 | 0xc, t.word(0x7000, 1, rn, 3), t.word(0x8800, 2, rn, 2), 0xf8d00004 | rn << 16 | 3 << 12];
      for (const move of [t.imm(0x3000, rn, 8), t.imm(0x3800, rn, 4), 0x4600 | 9 << 3 | rn, t.word(0x6800, rn, 5, 4), 0xf1000008 | rn << 16 | rn << 8]) {
        for (const u of uses) thumbSeq('base', [move, u, pick(uses), plain()]);
      }
    }

    // PC as an operand at each position.
    const reads = [() => 0x4678, () => 0x4478, () => t.imm(0x4800, pick(lo), pick([0, 1, 2, 3, 6])), () => t.imm(0xa000, pick(lo), pick([0, 1, 4])),
      () => 0xf20f0004, () => 0xf2af0004, () => 0xf8df0000 | pick([0, 4, 8, 12, 28]), () => 0x447a];
    for (let position = 0; position < 6; ++position) {
      for (const read of reads) {
        const words = [];
        for (let k = 0; k < position; ++k) words.push(filler());
        words.push(read(), plain());
        if (below(2) === 0) words.push(reads[below(reads.length)]());
        thumbSeq('pc', words);
      }
    }

    // A taken or not taken branch within the page, last.
    const branches = (): number[] => [
      0xe000 | pick([0, 0x10, 0x7f0]), 0xd000 | pick([0, 1, 2, 3, 10, 11, 12, 13]) << 8 | pick([0, 4, 0xf0]), 0xb100 | below(2) << 11 | 3 << 3 | 6, 0x4770, 0x4780 | 12 << 3,
      0xf000b810 | below(2) << 16, 0xf000f810, 0xf000e810, 0x4687 | 12 << 3, 0xbd00,
    ];
    for (let length = 2; length <= MAX; ++length) for (const branch of branches()) {
      const words = [flagged()];
      while (words.length < length - 1) words.push(filler());
      words.push(branch);
      thumbSeq('branch', words);
    }

    // An IT block in the middle, at the end, and cut short.
    for (let k = 0; k < 24; ++k) {
      const pre = [], post = [];
      for (let j = below(3); j > 0; --j) pre.push(below(2) === 0 ? flagged() : filler());
      for (let j = 1 + below(2); j > 0; --j) post.push(filler());
      const length = 1 + below(Math.min(4, MAX - pre.length - 1));
      const words = block(itCond(), length);
      thumbSeq('it-middle', [...pre, ...words, ...post].slice(0, MAX));
      thumbSeq('it-end', [...pre, ...words].slice(0, MAX));
      if (length >= 2) thumbSeq('it-cut', [...pre, ...words.slice(0, 1 + 1 + below(length - 1))].slice(0, MAX));
    }

    for (let k = 0; k < 60; ++k) {
      const words: number[] = [];
      const length = 2 + below(MAX - 1);
      while (words.length < length) {
        const room = length - words.length;
        if (room >= 2 && below(5) === 0) words.push(...block(itCond(), Math.min(room - 1, 1 + below(3))));
        else words.push(pick([flagged, plain, access, () => reads[below(reads.length)]()])());
      }
      thumbSeq('mixed', words.slice(0, length));
    }
  }
}
