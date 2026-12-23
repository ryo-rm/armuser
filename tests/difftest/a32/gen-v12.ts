// Hardware observations for the 32-bit compiled-code work. Keep the v11 prefix byte-for-byte reproducible.
import type { Emit, Setup, Cell } from './gen.ts';

// ITSTATE = condition:mask. The tail bit of the mask sets the position in the block, the bits above it the
// then/else pattern of the later slots. Each condition passes and fails at each position, then AL at each position.
const MATRIX = 14 * 8 + 4;

export function passes(cond: number, nzcv: number): boolean {
  const [n, z, c, v] = [3, 2, 1, 0].map(i => (nzcv >> i & 1) !== 0);
  const held = [z, c, n, v, c && !z, n === v, !z && n === v, true][cond >> 1];
  return cond < 14 && cond & 1 ? !held : held;
}

// One sweep of the matrix per form. The outside-IT cases do not advance it.
const unmapped = [0, 0xfffffff0, 0x80000000, 0x00001000, 0xffff0000, 0x7ffffff0];
export const hint = (rn: number): Setup => (r, _mem, i) => {
  r[rn] = unmapped[i % unmapped.length];
  r[2] = [0, 4, 0xfffffffc, 0x7ffffffc][i >> 1 & 3];
};

export function matrix(): (i: number, bits: (k: number) => number) => Cell | undefined {
  let next = 0;
  return (i, bits) => {
    if (i < 4) return undefined;
    const cell = next++ % MATRIX;
    const al = cell >= 112;
    const cond = al ? 14 : cell >> 3;
    const tail = al ? cell - 112 : cell >> 1 & 3;
    const want = al || (cell & 1) === 0;
    const pattern = al ? 0 : bits(4) << tail + 1 & 15;
    let nzcv = bits(4);
    while (passes(cond, nzcv) !== want) nzcv = bits(4);
    return { it: cond << 4 | pattern | 1 << tail, nzcv: nzcv << 28 >>> 0 };
  };
}

export function observations(emit: Emit, data: number): void {
  const base: Setup = r => { r[1] = data + 48; r[2] = 4; r[13] = data + 64; };
  const bases: Setup = r => { r[1] = r[3] = r[6] = data + 48; r[10] = 4; r[13] = data + 64; };
  const family = (name: string, words: number[], setup?: Setup): void => {
    const cells = matrix();
    const count = Math.max(12, 4 + Math.ceil(MATRIX / words.length));
    for (const word of words) emit('t-extra-' + name, word >>> 0, setup, 14, 'matrix', undefined, count, 0, [], undefined, cells);
  };
  const modified = (op: number, s: number, rn: number, rd: number, imm: number): number =>
    0xf0000000 | op << 21 | s << 20 | rn << 16 | rd << 8 | (imm & 0x800) << 15 | (imm & 0x700) << 4 | imm & 255;
  const shifted = (op: number, s: number, rn: number, rd: number, kind: number, amount: number): number =>
    0xea000002 | op << 21 | s << 20 | rn << 16 | rd << 8 | kind << 4 | (amount & 3) << 6 | (amount & 28) << 10;

  // Wide MOV and MVN, and immediate shifts, with the unused Rn field 1111.
  const moves: number[] = [];
  for (const op of [2, 3]) for (const s of [0, 1]) {
    for (const imm of [0x81, 0x400, 0x4ff, 0x700, 0xc00 | 0x55, 0x800 | 0x7f]) moves.push(modified(op, s, 15, 2 + 6 * (imm & 1), imm));
    for (let kind = 0; kind < 4; ++kind) for (const amount of [0, 1, 31]) moves.push(shifted(op, s, 15, 8 * (amount & 1), kind, amount));
  }
  family('it-move', moves);

  // The other wide data-processing forms that are inline outside IT.
  const dp: number[] = [];
  for (const op of [0, 1, 2, 4, 8, 10, 11, 13, 14]) for (const s of [0, 1]) {
    for (const imm of [0x81, 0x481, 0xc01, 0x7ff]) dp.push(modified(op, s, 1, 3, imm));
    for (const [kind, amount] of [[0, 0], [0, 7], [1, 7], [2, 7], [3, 31], [3, 0]]) dp.push(shifted(op, s, 1, 3, kind, amount));
  }
  for (const op of [0, 4, 8, 13]) {
    dp.push(modified(op, 1, 1, 15, 0x81), modified(op, 1, 1, 15, 0x4ff), shifted(op, 1, 1, 15, 0, 0), shifted(op, 1, 1, 15, 2, 31));
  }
  family('it-dp', dp);

  // Wide add and subtract of an immediate, MOVW and MOVT, ADR, high-register ADD and MOV, SP-relative address.
  family('it-fdata', [0xf2010003, 0xf2a10003, 0xf20f0004, 0xf2af0004, 0xf24a30cd, 0xf2c17034, 0xf64101d1, 0xf64f77ff, 0xf6cf77ff,
    0xeb0d0d82, 0xf10d0d08, 0xf2ad0d08, 0xea4f000d, 0x4488, 0x4688, 0x4468, 0x4485, 0x4644, 0x4619, 0x4613, 0xa001, 0xa801,
    0xb002, 0xb082, 0x2120, 0x2181, 0x3301, 0x1814, 0x18a3, 0x4652], base);

  family('it-bits', [0xf3411047, 0xf3c11047, 0xf3611047, 0xf36f1047, 0xf3c11887, 0xf3410ec3, 0xfa91f081, 0xfa91f091, 0xfa91f0a1, 0xfa91f0b1,
    0xfab1f081, 0xfb91f0f2], base);
  const extend: number[] = [];
  for (let kind = 0; kind < 6; ++kind) for (const rn of [1, 15]) for (const rot of [0, 1, 3]) extend.push(0xfa00f082 | kind << 20 | rn << 16 | rot << 4);
  for (const op of [0xb208, 0xb248, 0xb288, 0xb2c8, 0xba08, 0xba48, 0xbac8]) extend.push(op);
  family('it-extend', extend, base);

  const dual: number[] = [];
  for (const mode of [0xe8600000, 0xe9400000, 0xe9600000]) for (const up of [0, 1]) for (const load of [0, 1]) {
    dual.push(mode | up << 23 | load << 20 | 0x10302);
  }
  dual.push(0xe9df0301, 0xe95f0301, 0xe9d11200, 0xe9d1d300);
  family('it-dual', dual, base);

  const vector: number[] = [];
  for (const sz of [0, 0x100]) {
    for (const load of [0, 1]) {
      for (const up of [0, 1]) vector.push(0xed412a02 | up << 23 | load << 20 | sz);
      vector.push(load ? 0xecfd2a04 | sz : 0xed6d2a04 | sz, 0xedc1fa00 | load << 20 | sz);
      for (const mode of [0xec800000, 0xeca00000, 0xed200000]) vector.push(mode | 0x412a04 | load << 20 | sz);
    }
    for (const up of [0, 1]) vector.push(0xed5f2a02 | up << 23 | sz);
  }
  family('it-vector', vector, r => { r[1] = data + 44; r[13] = data + 64; });

  // The instructions that run inside IT blocks in gzip -c on the Debian armhf BusyBox, in descending order of execution count.
  family('it-gzip', [0xf44f4200, 0xf44f4100, 0x2120, 0x4619, 0x4613, 0x2180, 0xf50353d6, 0xf10a0a01, 0xeb04030a, 0x781e, 0xf24171d1,
    0xf64101d1, 0xeb0214e0, 0xeb0413d2, 0x18a3, 0x1814, 0x4652, 0x3301, 0xf04f0a00, 0xf811a00a, 0xeba00a01, 0x68b1, 0x4661, 0x464a], bases);

  // Thumb PLD, PLI and PLDW treated as hints: they must not fault, wherever the address points.
  for (const [name, imm, neg, literal] of [['pld', 0xf890, 0xf810, 0xf81f], ['pli', 0xf990, 0xf910, 0xf91f], ['pldw', 0xf8b0, 0xf830, 0]] as const) {
    const cells = matrix();
    const hints = (word: number, rn: number): void =>
      emit('t-extra-' + name, word >>> 0, hint(rn), 14, 'matrix', undefined, 24, 0, [], undefined, cells);
    for (const rn of [1, 13]) {
      for (const offset of [0, 0xfff]) hints((imm | rn) << 16 | 0xf000 | offset, rn);
      for (const offset of [0, 0xff]) hints((neg | rn) << 16 | 0xfc00 | offset, rn);
      for (let shift = 0; shift < 4; ++shift) hints((neg | rn) << 16 | 0xf002 | shift << 4, rn);
    }
    if (literal) for (const up of [0, 0x80]) for (const offset of [0, 0xfff]) hints((literal | up) << 16 | 0xf000 | offset, 0);
  }

  // PC as an operand in Thumb high-register ADD and MOV. CMP with PC is UNPREDICTABLE and the decoder refuses it.
  const high: number[] = [];
  for (const rd of [0, 3, 8, 12, 14]) high.push(0x4400 | (rd & 8) << 4 | 15 << 3 | rd & 7);
  for (const rd of [0, 3, 8, 12, 13, 14]) high.push(0x4600 | (rd & 8) << 4 | 15 << 3 | rd & 7);
  family('pc-high', high);
  for (const word of [0x4578, 0x45f8, 0x458f, 0x45bf]) emit('t-extra-refused-cmp-pc', word, undefined, 14, 'outside');

  // PC as Rn or Rm in A32 data processing, with a register or an immediate-shifted register. Register-controlled
  // shifts keep PC out of all four fields.
  for (let op = 0; op < 16; op++) {
    const test = op >= 8 && op < 12;
    const move = op === 13 || op === 15;
    for (const s of test ? [1] : [0, 1]) {
      for (let kind = 0; kind < 4; kind++) for (const n of [0, 1, 31]) {
        const word = op << 21 | s << 20 | n << 7 | kind << 5;
        if (!move) {
          emit('extra-dp-pc-rn', word | 15 << 16 | 2, undefined, 14, undefined, undefined, 6);
          emit('extra-dp-pc-both', word | 15 << 16 | 15, undefined, 14, undefined, undefined, 6);
        }
        emit('extra-dp-pc-rm', word | (move ? 0 : 1 << 16) | 15, undefined, 14, undefined, undefined, 6);
      }
    }
  }
}
