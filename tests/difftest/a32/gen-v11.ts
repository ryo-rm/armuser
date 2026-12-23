// Additional A76 observations. Keep the v10 prefix byte-for-byte reproducible.
import fs from 'node:fs';
import type { Emit, Setup } from './gen.ts';
import { operands, neonThumb } from './gen-neon.ts';
import { dsp } from './gen-dsp.ts';

export function extra(emit: Emit, data: number): void {
  const vector = (name: string, w: number, setup?: Setup, follow = 0, next: number[] = []): void => {
    for (const t of [false, true]) {
      emit((t ? 't-' : '') + 'extra-' + name, t ? neonThumb(w) : w, setup, w >>> 28,
        t ? 'outside' : undefined, operands, setup ? 1 : 6, follow, next.map(x => t ? neonThumb(x) : x));
    }
  };
  // Move Dd to the high bank, then overlap Dd with Dm and Dn. Do not
  // rewrite immediate or lane bits as though they were register numbers.
  for (const width of ['d', 'q']) {
    const rows = fs.readFileSync(new URL('neon-' + width + '.txt', import.meta.url), 'utf8');
    for (const line of rows.trim().split('\n')) {
      const w = parseInt(line, 16);
      const imm = (w & 0x800010) === 0x800010;
      const scalar = (w & 0x800050) === 0x800040 && (w >>> 20 & 3) !== 3;
      const three = !(w & 0x800000) || (!imm && !scalar && (w >>> 20 & 3) !== 3);
      const high = (w & ~0x40f000) | 0x40e000;
      vector('bank', high);
      if (scalar) {
        lanes(vector, w);
      } else if (!imm || (w & 0x380080)) {
        const source = high & ~47 | 46; // D30 or Q15
        if (!/ v(trn|uzp|zip)/.test(line)) vector('alias-m', source);
        if (three) {
          vector('alias-n', high & ~0xf0080 | 0xe0080);
          vector('alias-nm', w & ~0xf00af | 0xe00ae);
        }
      }
    }
  }
  for (const q of [0, 64]) {
    for (const op of [1, 5]) lanes(vector, 0xf2a20064 | q << 18 | op << 8);
    for (const u of [0, 1 << 24]) for (const op of [14, 15]) for (const bits of [1, 32]) {
      vector('fixed', 0xf2800014 | u | (64 - bits) << 16 | op << 8 | q);
    }
    // Sticky QC or SIMD floating exceptions followed by VFP divide, add and VMRS.
    for (const first of [0xf2020014, 0xf3020d14, 0xf2020d04]) {
      vector('flags', first | q, undefined, 0, [0xee832b04, 0xee732ba4, 0xeef15a10]);
    }
  }
  for (const reg of [16, 19, 23, 27, 31]) {
    vector('upper', 0xf2400800 | (reg & 15) << 12 | (reg & 15) << 16 | 0x80 | 0x20 | (reg & 15));
  }
  for (const odd of [1, 1 << 12, 1 << 16]) vector('odd-q', 0xf2020844 | odd);
  for (const w of [0xee40fb10, 0xee50fb10]) vector('refused-vmov', w);
  for (const load of [0, 1 << 21]) {
    for (const type of [7, 8, 4, 0]) {
      const w = 0xf4410000 | load | type << 8;
      for (const rm of [0, 1, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 14]) {
        vector('post', w | rm, r => { r[rm] = 37; r[1] = data; });
      }
      const bytes = type === 7 ? 8 : type === 8 ? 16 : type === 4 ? 24 : 32;
      for (let cut = 1; cut < bytes; ++cut) {
        vector(load ? 'ro-load' : 'ro-store', w | 13, r => { r[1] = data + 128 - cut; }, 7);
      }
      vector('refused-wrap', w | 15, r => { r[1] = 0xfffffffc; });
      vector('refused-pc', w | 0xe000f);
      if (type !== 7) vector('refused-list', w | 0xf00f, r => { r[1] = data; });
    }
  }
  exclusive(emit, data);
  dsp((name, word, setup, cond, mode) => {
    const t = !!mode;
    const kind = name.replace(/^(t-)?dsp-/, '');
    if (kind === 'barrier') return;
    const mul = /half|dual|high|distance/.test(kind);
    const shift = t ? 8 : mul ? 16 : 12;
    const base = word & ~(15 << shift);
    const probe = (tag: string, w: number): void => emit((t ? 't-' : '') + 'extra-dsp-' + tag, w, setup, cond, mode, undefined, 4);
    for (const rd of [1, 2, 15]) probe(rd === 15 ? 'pc' : 'alias', base | rd << shift);
    if (!kind.startsWith('sat')) {
      // Rn and Rm alias. Multiply forms encode the second ARM input in bits 11:8.
      const source = t || !mul ? 16 : 8;
      probe('inputs', word & ~15 | (word >>> source & 15));
    }
    if (!t) {
      if (kind === 'parallel' || kind === 'q' || kind === 'sel' || kind === 'sat16') {
        for (const field of [1, 5, 14]) probe('reserved', word & ~0xf00 | field << 8);
      }
      if ((kind === 'half' || kind === 'word-half') && !(word & 0xf000)) {
        for (const field of [1, 5, 15]) probe('reserved', word | field << 12);
      }
    }
  });
}

function lanes(vector: (name: string, w: number) => void, w: number): void {
  const half = (w >>> 20 & 3) === 1;
  for (const m of half ? [0, 7] : [0, 9, 15]) {
    for (let lane = 0; lane < (half ? 4 : 2); ++lane) {
      const field = lane << (half ? 3 : 4);
      vector('lane', w & ~47 | m | (field & 8) | (field & 16) << 1);
    }
  }
}

function exclusive(emit: Emit, data: number): void {
  const setup: Setup = r => { r[1] = data; };
  emit('extra-refused-odd', 0xe1b15f9f, setup);
  emit('t-extra-odd', 0xe8d1567f, setup, 14, 'outside');
  for (const t of [false, true]) {
    const loads = t ? [0xe8d10f4f, 0xe8d10f5f, 0xe8510f00, 0xe8d1457f] : [0xe1d10f9f, 0xe1f10f9f, 0xe1910f9f, 0xe1b14f9f];
    const stores = t ? [0xe8c12f43, 0xe8c12f53, 0xe8412300, 0xe8c16773] : [0xe1c13f92, 0xe1e13f92, 0xe1813f92, 0xe1a13f96];
    for (const [i, load] of loads.entries()) {
      const pair = (name: string, next: number[]): void =>
        emit((t ? 't-' : '') + 'extra-' + name, load, setup, 14, t ? 'outside' : undefined, undefined, 12, 6, next);
      for (const [j, store] of stores.entries()) if (i !== j) pair('mixed-' + j, [store]);
      pair('intervene', [t ? 0xf8c12000 : 0xe5812000, stores[i]]);
      // Store the same bytes as well, distinguishing lost reservations from
      // a value mismatch. The low word of LDREXD is r4.
      pair('same-value', [t ? [0xf8810000, 0xf8a10000, 0xf8c10000, 0xf8c14000][i]
        : [0xe5c10000, 0xe1c100b0, 0xe5810000, 0xe5814000][i], stores[i]]);
      if (t) emit('t-extra-it', load, setup, 14, 'pair-pass', undefined, 12, 6, [stores[i]]);
    }
  }
}
