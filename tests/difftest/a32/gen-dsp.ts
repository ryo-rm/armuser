// v10 pairs A32 and T32 encodings with the same register assignments.
// Long products use r0:r3 (low:high), other accumulates read r3.
import type { Emit, Setup } from './gen.ts';

const edges = [
  [0x80008000, 0x80008000, 0], [0x7fff7fff, 0x7fff7fff, 0x7fffffff],
  [0x80807f7f, 0x017fff80, 0x80000000], [0xffff0000, 0x0001ffff, -1],
  [0x80000000, -1, 0x7fffffff], [0x7fffffff, 1, 0x80000000],
  [0xff00ff00, 0x00ff00ff, -1], [0, 0, 0],
];
const operands: Setup = (r, _mem, i) => {
  if (i < 16) [r[1], r[2], r[3]] = edges[i % 8];
};

export function dsp(emit: Emit): void {
  function pair(name: string, arm: number, thumb: number): void {
    emit('dsp-' + name, arm, operands, 14, undefined, undefined, 24);
    emit('t-dsp-' + name, thumb, operands, 14, 'outside', undefined, 24);
  }
  for (const mode of [0, 1, 2, 4, 5, 6]) {
    for (const [op, t] of [[0, 9], [1, 10], [2, 14], [3, 13], [4, 8], [7, 12]]) {
      pair('parallel', 0x06010f12 | (mode + 1) << 20 | op << 5, 0xfa01f002 | t << 20 | mode << 4);
    }
  }
  pair('sel', 0x06810fb2, 0xfaa1f082);
  for (let op = 0; op < 4; ++op) {
    pair('q', 0x01020051 | op << 21, 0xfa82f081 | (op & 1) << 5 | (op >> 1) << 4);
    const a = op << 5, t = (op & 1) << 5 | (op >> 1) << 4;
    pair('half', 0x01600281 | a, 0xfb11f002 | t);
    pair('half', 0x01003281 | a, 0xfb113002 | t);
    pair('half-long', 0x01430281 | a, 0xfbc10382 | t);
    pair('dual-long', 0x07430211 | a, 0xfbc103c2 | (op >> 1) << 20 | (op & 1) << 4);
  }
  for (const bit of [0, 1]) {
    pair('word-half', 0x012002a1 | bit << 6, 0xfb31f002 | bit << 4);
    pair('word-half', 0x01203281 | bit << 6, 0xfb313002 | bit << 4);
    pair('high', 0x075032d1 | bit << 5, 0xfb613002 | bit << 4);
    for (const ra of [3, 15]) {
      const acc = ra << 12;
      pair('high', 0x07500211 | acc | bit << 5, 0xfb510002 | acc | bit << 4);
      for (const sub of [0, 1]) {
        pair('dual', 0x07000211 | acc | sub << 6 | bit << 5, (sub ? 0xfb410002 : 0xfb210002) | acc | bit << 4);
      }
    }
    for (const count of [0, 1, 15, 16, 31]) {
      const shift = (count >> 2) << 12 | (count & 3) << 6;
      pair('pack', 0x06810012 | count << 7 | bit << 6, 0xeac10002 | shift | bit << 5);
      for (const limit of [0, 7, 15, 31]) {
        const a = 0x06a00011 | bit << 22 | limit << 16 | count << 7;
        const t = 0xf3010000 | bit << 23 | limit | shift;
        pair('sat', a, t);
        if (count) pair('sat', a | 64, t | 1 << 21);
        else emit('dsp-sat', a | 64, operands, 14, undefined, undefined, 24);
      }
    }
    for (const limit of [0, 7, 15]) pair('sat16', 0x06a00f31 | bit << 22 | limit << 16, 0xf3210000 | bit << 23 | limit);
  }
  for (const ra of [3, 15]) pair('distance', 0x07800211 | ra << 12, 0xfb710002 | ra << 12);
  for (const code of [0x0e070fba, 0x0e070f9a, 0x0e070f95]) pair('barrier', code, 0xe0000000 | code);
}
