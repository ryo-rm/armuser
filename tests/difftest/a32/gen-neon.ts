// v8 keeps the v7 prefix and regset format. Follow 6 runs an exclusive
// sequence to a breakpoint with no intervening single-step exception.
import fs from 'node:fs';
import type { Emit, Setup } from './gen.ts';
import type { FpInput } from './gen-vfp.ts';
import { Draws } from '../../../tools/a64spec.ts';

const edges = [0, 1, 0xffffffff, 0x80000000, 0x7fffffff, 0x80808080, 0x7fff8000,
  0x7f800000, 0xff800000, 0x7fc01000, 0x7f800001, 0x007fffff, 0x80000001, 0x3f800001];
const random = new Draws('neon-v8');
export const operands: FpInput = (d, i) => {
  const lane = (j: number): bigint => BigInt(i < edges.length ? edges[(i + j) % edges.length] : random.bits(32));
  for (let j = 0; j < 32; j++) d[j] = lane(j) | lane(j + 3) << 32n;
  return (i & 3) << 22 | (i & 12) << 22 | (i % 5 === 4 ? 0x0800009f : 0) | (i & 1) << 26;
};

export function neonThumb(w: number): number {
  switch (w >>> 24) {
    case 0xf2: return 0xef000000 | w & 0xffffff;
    case 0xf3: return 0xff000000 | w & 0xffffff;
    case 0xf4: return 0xf9000000 | w & 0xffffff;
    default: return w;
  }
}

export function neon(emit: Emit, data: number): void {
  const vector = (name: string, w: number): void => {
    emit('neon-' + name, w, undefined, w >>> 28, undefined, operands, 24);
    emit('t-neon-' + name, neonThumb(w), undefined, 14, 'slots-0', operands, 24);
  };
  for (const width of ['d', 'q']) {
    const pairs = fs.readFileSync(new URL('neon-' + width + '.txt', import.meta.url), 'utf8');
    for (const row of pairs.trim().split('\n')) {
      const [word, , , , name] = row.split(' ');
      vector(name, parseInt(word, 16));
    }
  }
  for (const q of [0, 64]) {
    for (const [i, op] of ['vmla', 'vmls', 'vrecps', 'vrsqrts'].entries()) {
      vector(op, 0xf2020d14 | q | (i & 1) << 21 | (i & 2) << 8);
    }
    for (const op of [1, 5]) vector(op === 1 ? 'vmla-lane' : 'vmls-lane', 0xf2a20064 | q << 18 | op << 8);
    vector('vswp', 0xf3b20004 | q);
    // Modified immediates, including shifted masks, per-byte masks and FP.
    for (let mode = 0; mode < 16; mode++) for (const invert of [0, 32]) {
      if (mode === 15 && invert) continue;
      vector('immediate', 0xf3c5e01a | q | invert | mode << 8);
    }
    // Read the accumulator as a multiplicand, including in the top D pair.
    for (const base of [0xf240e0be, 0xf240ecbe, 0xf240edbe]) {
      vector('overlap', base | q | 14 << 16);
    }
    for (const size of [0, 32, 0x400000]) vector('vdup-core', 0xee800b10 | q << 15 | size);
  }
  for (let n = 0; n < 4; n++) {
    for (const extend of [0, 64]) vector(extend ? 'vtbx' : 'vtbl', 0xf3b20806 | n << 8 | extend);
  }
  for (const base of [0xee000b10, 0xee100b10, 0xee900b10]) {
    for (const size of [1, 2, 4]) {
      if (size === 4 && base === 0xee900b10) continue;
      for (let i = 0; i < 8; i += size) {
        vector('vmov-core', base | (size === 1 ? 0x400000 : size === 2 ? 32 : 0) | (i & 4) << 19 | (i & 3) << 5);
      }
    }
  }
  structures(emit, data);
  exclusive(emit, data);
}

function structures(emit: Emit, data: number): void {
  // Legal alignment and lane fields for each structure type.
  const masks = [
    [0xfff, 0xfff, 0xffff, 0xfff, 0x333, 0x333, 0x3333, 0x3333, 0x777, 0x777, 0x7777],
    [0x5555, 0xffff, 0x5555, 0xffff, 0x3333, 0xffff, 0x5555, 0xffff, 0x909, 0x3333, 0x1111, 0x7777, 0xff5, 0xfff, 0x555, 0xafff],
  ];
  for (const [single, types] of masks.entries()) for (const [type, mask] of types.entries()) {
    for (let a = 0; a < 16; a++) {
      if (!(mask & 1 << a)) continue;
      const fields = single ? 1 + type % 4 : [4, 4, 1, 2, 3, 3, 1, 1, 2, 2, 1][type];
      const size = type >= 12 ? Math.min(2, a >> 2) : type >> 2;
      const bytes = single ? fields << size : 8 * [4, 4, 4, 4, 3, 3, 3, 1, 2, 2, 2][type];
      const aligned = !single ? a & 3 : type >= 12 || size < 2 ? a & 1 : a & 3;
      for (const load of type >= 12 ? [1] : [0, 1]) for (const post of [15, 13, 2]) {
        const arm = 0xf4410000 | single << 23 | load << 21 | type << 8 | a << 4 | post;
        for (const t of [false, true]) {
          const name = (t ? 't-' : '') + 'neon-' + (load ? 'vld' : 'vst') + fields + (single ? type >= 12 ? '-all' : '-lane' : '-multi');
          const access = (suffix: string, offset: number, retry = 0): void => {
            emit(name + suffix, t ? neonThumb(arm) : arm, r => { r[1] = data + offset; r[2] = 37; },
              15, t ? 'outside' : undefined, operands, 1, retry);
          };
          access('', 0);
          access(aligned ? '-align' : '', 1);
          access('-page', 128, 1);
          // Explicit alignment can still leave a partial list on the first page.
          const step = !aligned ? 1 : !single ? 4 << aligned :
            type >= 12 && a >= 12 ? 16 : fields === 4 && size === 2 && aligned === 1 ? 8 : bytes;
          for (let cut = step; cut < bytes; cut += step) access('-page', 128 - cut, cut % 2 ? 1 : 5);
        }
      }
    }
  }
}

function exclusive(emit: Emit, data: number): void {
  for (const t of [false, true]) {
    const prefix = t ? 't-sync-' : 'sync-';
    const mode = t ? 'outside' : undefined;
    const clear = t ? 0xf3bf8f2f : 0xf57ff01f;
    for (const [i, op] of ['dsb', 'dmb', 'isb'].entries()) emit(prefix + op, (t ? 0xf3bf8f4f : 0xf57ff04f) + 16 * i, undefined, 15, mode);
    emit(prefix + 'clrex', clear, undefined, 15, mode);
    for (const [i, suffix] of ['b', 'h', 'w', 'd'].entries()) {
      const load = (t ? [0xe8d10f4f, 0xe8d10f5f, 0xe8510f00, 0xe8d1457f] : [0xe1d10f9f, 0xe1f10f9f, 0xe1910f9f, 0xe1b14f9f])[i];
      const store = (t ? [0xe8c12f43, 0xe8c12f53, 0xe8412300, 0xe8c16773] : [0xe1c13f92, 0xe1e13f92, 0xe1813f92, 0xe1a13f96])[i];
      exclusivePair(emit, data, prefix, suffix, mode, clear, load, store, i > 0);
    }
  }
}

// A load and the store that pairs with it: together, after CLREX, alone, and the load at a misaligned address and on an unmapped page.
export function exclusivePair(emit: Emit, data: number, prefix: string, suffix: string, mode: 'outside' | undefined, clear: number, load: number, store: number, aligned: boolean): void {
  const setup: Setup = r => { r[1] = data; };
  emit(prefix + 'pair-' + suffix, load, setup, 14, mode, undefined, 12, 6, [store]);
  emit(prefix + 'clear-' + suffix, load, setup, 14, mode, undefined, 12, 6, [clear, store]);
  emit(prefix + 'store-' + suffix, store, setup, 14, mode);
  emit(prefix + 'load-' + suffix, load, setup, 14, mode);
  if (aligned) emit(prefix + 'load-align', load, r => { r[1] = data + 1; }, 14, mode);
  emit(prefix + 'load-page', load, r => { r[1] = data + 128; }, 14, mode, undefined, 1, 1);
}
