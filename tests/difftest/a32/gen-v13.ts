// Control flow in IT blocks and in A32 under every condition, on hardware. Keep the v12 prefix byte-for-byte reproducible.
import type { Emit, Setup, Cell } from './gen.ts';
import { passes } from './gen-v12.ts';

const PC = 0x30000100;
type Cells = (i: number, bits: (k: number) => number) => Cell | undefined;

// A branch target one page of code away from the case, in Thumb or A32 state, rotating with the trial.
export function destination(i: number): number {
  return PC + 0x40 + (i >> 2 & 3) * 4 + ((i >> 1 & 1) !== 0 ? 0 : 1);
}

const nzcvFor = (cond: number, want: boolean, bits: (k: number) => number): number => {
  let nzcv = bits(4);
  while (passes(cond, nzcv) !== want) nzcv = bits(4);
  return nzcv << 28 >>> 0;
};

// The first four trials stay outside IT. Then each condition passes and fails at the listed positions
// (0 is the last slot of the block), then AL at each of them.
function positions(tails: readonly number[]): Cells {
  const sweep = 28 * tails.length + tails.length;
  let next = 0;
  return (i, bits) => {
    if (i < 4) return undefined;
    const cell = next++ % sweep;
    const al = cell >= 28 * tails.length;
    const tail = tails[al ? cell - 28 * tails.length : cell % tails.length];
    const slot = al ? 0 : Math.floor(cell / tails.length);
    const cond = al ? 14 : slot >> 1;
    const pattern = al || tail === 0 ? 0 : bits(4) << tail + 1 & 15;
    return { it: cond << 4 | pattern | 8 >> tail, nzcv: nzcvFor(cond, al || (slot & 1) === 0, bits) };
  };
}

export const itMask = (cond: number, pattern: string): number => {
  let mask = 8 >> pattern.length;
  for (let k = 0; k < pattern.length; ++k) mask |= ((pattern[k] === 't' ? 0 : 1) ^ (cond & 1)) << 3 - k;
  return mask;
};

// "it<c>" and up to three more slots, the last of which is a control-flow form; the block runs from its IT instruction.
function blocks(emit: Emit, data: number): void {
  const fill = [0x2001, 0x3101, 0x2a05, 0x4419, 0x2300, 0x428a, 0x6860, 0xf2010003, 0xf1010081];
  const kinds: [string, number, (r: number[], mem: number[], i: number) => void][] = [
    ['bx', 0x4770, () => undefined], ['blx', 0x47e0, () => undefined], ['b', 0xe010, () => undefined], ['b-wide', 0xf000b810, () => undefined],
    ['bl', 0xf000f810, () => undefined], ['blx-imm', 0xf000e810, () => undefined], ['pop', 0xbd10, (_r, mem, i) => { mem[17] = destination(i); }],
    ['ldr-pc', 0xf8d5f004, (_r, mem, i) => { mem[17] = destination(i); }], ['mov-pc', 0x46e7, () => undefined],
    ['add-pc', 0x4497, (r, _mem, i) => { r[2] = 0x20 + (i >> 2 & 3) * 2 + (i & 1); }],
    ['table', 0xe8d5f002, (r, mem) => { r[2] = 1; mem[16] = 0x00300020; }], ['pop-wide', 0xe8bd8001, (_r, mem, i) => { mem[17] = destination(i); }],
  ];
  for (const [kind, last, extra] of kinds) {
    for (let length = 1; length <= 4; ++length) {
      for (let k = 0; k < 5; ++k) {
        const cond = (k * 3 + length + kind.length * 5) % 14;
        const pattern = Array.from({ length: length - 1 }, (_, j) => ((cond + j + k) & 1) === 0 ? 't' : 'e').join('');
        const body = Array.from({ length: length - 1 }, (_, j) => fill[(k * 5 + j * 3 + length) % fill.length]);
        const setup: Setup = (r, mem, i) => {
          r[4] = data + 48; r[5] = r[13] = data + 64; r[2] = 4;
          r[12] = r[14] = destination(i);
          extra(r, mem, i);
        };
        const sweep: Cells = (i, bits) => ({ it: 0, nzcv: nzcvFor(cond, (i >> 2 & 1) === 0, bits) });
        emit('t-extra-itcf-block-' + kind, 0xbf00 | cond << 4 | itMask(cond, pattern), setup, 14, 'outside', undefined, 8, 0, [...body, last], undefined, sweep);
      }
    }
  }
}

export function controlFlow(emit: Emit, data: number): void {
  const none = (): undefined => undefined;
  const last = positions([0]);
  const inside = positions([0, 1, 2, 3]);
  const family = (name: string, words: readonly number[], setup: (word: number) => Setup | undefined, cells: () => Cells = () => last, count = 62): void => {
    const sweep = cells();
    for (const word of words) emit('t-extra-' + name, word >>> 0, setup(word), 14, 'matrix', undefined, count, 0, [], undefined, sweep);
  };
  const jump = (...regs: number[]): (() => Setup) => () => (r, _mem, i) => { for (const x of regs) r[x] = destination(i); };
  const stack = (word: number): Setup => {
    const slot = 16 + (word & 0xff).toString(2).replaceAll('0', '').length;
    return (r, mem, i) => { r[13] = data + 64; mem[slot] = destination(i); };
  };
  const stackDown = (r: number[], mem: number[], i: number): void => { r[13] = data + 64; mem[15] = destination(i); };

  // The hot case of compiled code, "it eq; bxeq lr", and the other register branches.
  family('itcf-bx', [0x4770, 0x4710, 0x4760], jump(2, 12, 14));
  family('itcf-blx', [0x4790, 0x47f0], jump(2, 14));
  family('itcf-b', [0xe000, 0xe020, 0xe7e0, 0xe7ff, 0xe400, 0xe3ff], none);
  family('itcf-b-wide', [0xf000b810, 0xf7ffbff0, 0xf001b800, 0xf7ffb800], none);
  family('itcf-bl', [0xf000f810, 0xf7fffff0, 0xf001f800], none);
  family('itcf-blx-imm', [0xf000e810, 0xf7ffeff0, 0xf001e800], none);
  family('itcf-pop', [0xbd00, 0xbd10, 0xbd0f, 0xbdf0], stack);
  family('itcf-pop-wide', [0xe8bd8001, 0xe8bd80f0, 0xe89d8003], stack);
  family('itcf-ldmdb', [0xe93d8001, 0xe91d8003], () => stackDown);
  const through = (slot: number): Setup => (r, mem, i) => { r[5] = data + 64; r[2] = 1; mem[slot] = destination(i); };
  for (const [word, slot] of [[0xf8d5f000, 16], [0xf8d5f004, 17], [0xf855fc04, 15], [0xf855fb04, 16], [0xf855ff04, 17], [0xf855f022, 17]]) {
    family('itcf-ldr-pc', [word], () => through(slot));
  }
  family('itcf-ldr-pc', [0xf85dfb04], () => (r, mem, i) => { r[13] = data + 64; mem[16] = destination(i); });
  family('itcf-ldr-literal', [0xf8dff01c], () => (_r, mem, i) => { mem[0] = destination(i); });
  family('itcf-table', [0xe8d5f002, 0xe8d5f012], () => (r, mem) => { r[5] = data + 64; r[2] = 1; mem[16] = 0x00300020; });
  family('itcf-mov-pc', [0x4687, 0x4697, 0x46f7], jump(0, 2, 14));
  family('itcf-add-pc', [0x4487, 0x4497], () => (r, _mem, i) => { r[0] = r[2] = 0x20 + (i >> 1 & 3) * 2 + (i >> 2 & 1); });

  // Branches that are not last in the block, and the forms that are never legal in one: the hardware is recorded and the local refusal expected.
  const refused = (name: string, words: readonly number[], setup: Setup = (r, mem, i) => { r[2] = r[14] = destination(i); r[13] = data + 64; mem[16] = mem[17] = destination(i); }): void => {
    const sweep = inside;
    for (const word of words) emit('t-extra-refusal-it-' + name, word >>> 0, setup, 14, 'matrix', undefined, 60, 0, [], undefined, sweep);
  };
  refused('branch', [0x4770, 0x4790, 0xe010, 0xbd00, 0x4697]);
  refused('outside', [0xd001, 0xd1fe, 0xb100, 0xb900, 0xbf08, 0xbf04]);
  refused('wide', [0xf000b810, 0xf000f810, 0xf000e810, 0xe8bd8001, 0xf85dfb04, 0xe8d5f002], (r, mem, i) => {
    r[5] = data + 64; r[2] = 1; r[13] = data + 64; mem[16] = destination(i); mem[17] = 0x00300020;
  });

  blocks(emit, data);
  armState(emit, data);
}

// A32 branches and PC loads under each condition. The eight flag patterns of the first trials pass and fail every condition.
function armState(emit: Emit, data: number): void {
  const family = (name: string, word: number, setup?: Setup): void => {
    for (let cond = 0; cond < 15; ++cond) emit('extra-cf-' + name, word >>> 0, setup, cond, undefined, undefined, 8);
  };
  const jump = (...regs: number[]): Setup => (r, _mem, i) => { for (const x of regs) r[x] = destination(i >> 1 | i << 1); };
  const slot = (index: number): Setup => (r, mem, i) => { r[1] = r[13] = data + 64; mem[index] = destination(i >> 1 | i << 1); };
  for (const word of [0x0a000003, 0x0afffffc, 0x0a000100]) family('b', word);
  for (const word of [0x0b000003, 0x0bfffffc]) family('bl', word);
  for (const word of [0x012fff1e, 0x012fff12]) family('bx', word, jump(2, 14));
  family('blx', 0x012fff32, jump(2));
  family('ldr-pc', 0x0591f000, slot(16));
  family('ldr-pc', 0x0591f004, slot(17));
  family('ldr-pc', 0x05b1f004, slot(17));
  family('ldr-pc', 0x0491f004, slot(16));
  family('pop-pc', 0x049df004, slot(16));
  family('pop-pc', 0x08bd8001, slot(17));
  family('pop-pc', 0x08bd8010, slot(17));
  family('ldmdb-pc', 0x093d8001, slot(15));
  family('mov-pc', 0x01a0f00e, jump(14));
  family('mov-pc', 0x01a0f002, jump(2));
  family('add-pc', 0x0282f010, (r, _m, i) => { r[2] = destination(i >> 1 | i << 1) - 16; });
}
