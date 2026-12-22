// System-space instructions on hardware: hints, CPS, breakpoints and the traps, preloads and exchange. Keep the earlier forms byte-for-byte reproducible.
import type { Emit, Setup } from './gen.ts';
import { matrix, hint } from './gen-v12.ts';
import { exclusivePair } from './gen-neon.ts';


// Both sets of encodings: A32 words and the same T32 or T16 word outside IT and at every IT position.
export function system(emit: Emit, data: number): void {
  acquireRelease(emit, data);
  const arm = (name: string, words: readonly number[], condition = 14, count = 6, setup?: Setup): void => {
    for (const w of words) emit('extra-' + name, w >>> 0, setup, condition, undefined, undefined, count);
  };
  const thumb = (name: string, words: readonly number[], inIt = true, count = 6, setup?: Setup): void => {
    const cells = matrix();
    for (const w of words) emit('t-extra-' + name, w >>> 0, setup, 14, inIt ? 'matrix' : 'outside', undefined, count + (inIt ? 4 : 0), 0, [], undefined, inIt ? cells : undefined);
  };

  // Hints. WFI is refused; every other hint number runs as a no-op.
  const hints = [0, 1, 2, 4, 5, 6, 9, 15, 20, 0x80, 0xf0, 0xff];
  arm('hint', hints.map(h => 0x0320f000 | h));
  for (let cond = 0; cond < 15; ++cond) arm('hint', [0x0320f002, 0x0320f0f1], cond, 12);
  arm('undefined-wfi', [0x0320f003]);
  thumb('hint', [...hints.map(h => 0xf3af8000 | h), ...hints.map(h => 0xf3af8800 | h), ...[0xbf00, 0xbf10, 0xbf20, 0xbf40, 0xbf50, 0xbf60, 0xbff0]]);
  thumb('undefined-wfi', [0xf3af8003, 0xf3af8803, 0xbf30]);

  // CPS with every interrupt-mask combination, and the encodings the processor does not accept.
  const cpsA: number[] = [], cpsA_no: number[] = [], cpsT: number[] = [], cpsT_no: number[] = [];
  for (let imod = 0; imod < 4; ++imod) for (let m = 0; m < 2; ++m) for (let aif = 0; aif < 8; ++aif) for (const mode of [0, 0x13, 0x1f]) {
    const a = 0xf1000000 | imod << 18 | m << 17 | aif << 6 | mode;
    const ok = imod === 0 ? m === 1 : imod === 2 ? m === 1 || aif !== 0 : imod === 3 && aif !== 0;
    (ok ? cpsA : cpsA_no).push(a);
    for (const bit11 of [0, 0x800]) {
      const t = 0xf3af8000 | bit11 | imod << 9 | m << 8 | aif << 5 | mode;
      if (imod === 0 && m === 0) continue;
      const okT = imod === 0 ? true : imod === 2 ? true : imod === 3 && aif !== 0;
      (okT ? cpsT : cpsT_no).push(t);
    }
  }
  arm('cps', cpsA, 14, 2);
  arm('undefined-cps', cpsA_no, 14, 2);
  thumb('cps', cpsT, false, 2);
  thumb('undefined-cps', cpsT_no, false, 2);
  const t16 = (lo: number, hi: number): number[] => Array.from({ length: hi - lo + 1 }, (_, i) => lo + i);
  thumb('cps', [...t16(0xb600, 0xb61f), 0xb661, 0xb667, 0xb669, 0xb66f, 0xb671, 0xb677, 0xb679, 0xb67f], true, 4);
  thumb('undefined-cps', [...t16(0xb620, 0xb63f), 0xb660, 0xb668, 0xb670, 0xb678, ...t16(0xb680, 0xb6ff).filter(h => h % 5 === 0)], true, 4);
  arm('setpan', [0xf1100000, 0xf1100200, 0xf110000f, 0xf1100a0f]);

  // Breakpoints trap whatever the condition says. The two other breakpoint encodings of Linux are UDF words.
  for (let cond = 0; cond < 15; ++cond) arm('breakpoint-bkpt', [0x01200070, 0x0121bc73], cond, 12);
  arm('breakpoint-udf', [0x07f001f0], 14, 3);
  arm('undefined-udf', [0x07f000f0, 0x07f001f1, 0x07f101f0, 0x07f001f2, 0x07f0f0f0]);
  for (let cond = 0; cond < 16; ++cond) if (cond !== 14) arm('breakpoint-udf-cond', [0x07f001f0], cond, 12);
  thumb('breakpoint-bkpt', [0xbe00, 0xbe01, 0xbe7f, 0xbeff, 0xde01]);
  thumb('breakpoint-udf', [0xf7f0a000]);
  thumb('undefined-udf', [0xde00, 0xde02, 0xdeff, 0xf7f0a001, 0xf7f1a000, 0xf7f0a100], true, 4);

  // Refused system instructions.
  arm('undefined-hlt', [0x01000070, 0x0102bc73]);
  for (let cond = 1; cond < 14; cond += 4) arm('undefined-hlt', [0x01000070], cond, 12);
  arm('undefined-hvc', [0x01400070, 0x0142bc73]);
  arm('undefined-smc', [0x01600070, 0x01600071]);
  arm('undefined-eret', [0x0160006e]);
  // Like HLT, they raise SIGILL whatever the condition says.
  for (let cond = 0; cond < 14; ++cond) for (const [name, word] of [['hvc', 0x01400070], ['smc', 0x01600070], ['eret', 0x0160006e]] as const) arm('undefined-' + name + '-cond', [word], cond, 12);
  arm('undefined-sb', [0xf57ff070]);
  arm('undefined-rfe', [0xf8900a00, 0xf8900a00 | 1 << 16 | 1 << 21, 0xf9b00a00 | 3 << 16, 0xf8100a00 | 2 << 16]);
  arm('undefined-srs', [0xf8cd0500 | 0x13, 0xf94d0500 | 0x10, 0xf9ed0500 | 0x1f]);
  thumb('undefined-hlt', [0xba80, 0xbabf, 0xba81]);
  thumb('undefined-misc', [0xf3bf8f70, 0xf3de8f00, 0xf7e08000, 0xf7e08234, 0xf7f08000, 0xf7f18000, 0xe810c000, 0xe990c000 | 1 << 16, 0xe80dc000 | 0x13, 0xe98dc000 | 0x1f], true, 4);

  // BXJ is BX. The target is an aligned address in the code page, in either state.
  const jump: Setup = (r, _m, i) => { r[0] = 0x30000100 + (i & 1 ? 25 : 16); };
  arm('bxj', [0x012fff20], 14, 8, jump);
  thumb('bxj', [0xf3c08f00], false, 6, (r, _m, i) => { r[0] = 0x30000100 + (i & 1 ? 25 : 16); });

  // Preloads never fault. A register offset or base of PC is refused where the processor refuses it.
  const pre = (rn: number, rm: number): Setup => (r, mem, i) => { hint(rn)(r, mem, i, 0); r[rm] = r[2]; };
  for (const rn of [1, 13]) {
    for (const base of [0xf450f000, 0xf510f000, 0xf550f000]) {
      for (const imm of [0, 0xfff]) for (const u of [0, 1 << 23]) arm('preload', [base | u | rn << 16 | imm], 14, 6, hint(rn));
    }
    for (const base of [0xf650f000, 0xf710f000, 0xf750f000]) {
      for (const shift of [0, 0x80, 0x0e0 | 0x20, 0x860]) arm('preload', [base | rn << 16 | shift | 2], 14, 6, pre(rn, 2));
    }
  }
  arm('preload', [0xf55ff000, 0xf45ff0ff, 0xf5dff123], 14, 6, hint(1));
  arm('undefined-preload', [0xf650f00f | 1 << 16, 0xf710f002 | 15 << 16, 0xf750f00f | 1 << 16, 0xf710f00f | 15 << 16], 14, 6, hint(1));
  arm('preload', [0xf650f002 | 15 << 16, 0xf750f002 | 15 << 16], 14, 6, hint(1));
  // Thumb loads into PC are hints; a writeback form is refused.
  for (const rn of [1, 13]) {
    for (const op of [0xf890, 0xf8b0, 0xf990, 0xf9b0]) thumb('preload', [(op | rn) << 16 | 0xf000 | 0xabc, (op | rn) << 16 | 0xf000 | 0x7ff], true, 6, hint(rn));
    for (const op of [0xf810, 0xf830, 0xf910, 0xf930]) {
      thumb('preload', [(op | rn) << 16 | 0xfc00 | 0x40, (op | rn) << 16 | 0xf002 | 0x10, (op | rn) << 16 | 0xf003], true, 6, hint(rn));
      thumb('undefined-preload', [(op | rn) << 16 | 0xfb00 | 0x08, (op | rn) << 16 | 0xff00 | 0x10], true, 6, hint(rn));
    }
  }
  thumb('preload', [0xf81ff004, 0xf91ff004, 0xf83ff004, 0xf9bff004, 0xf8dff004].slice(0, 4), true, 6, hint(1));
}

// LDAEX and STLEX in place of LDREX and STREX, and the plain acquire and release accesses.
function acquireRelease(emit: Emit, data: number): void {
  for (const t of [false, true]) {
    const prefix = t ? 't-sync-ordered-' : 'sync-ordered-';
    const mode = t ? 'outside' : undefined;
    const clear = t ? 0xf3bf8f2f : 0xf57ff01f;
    for (const [i, suffix] of ['b', 'h', 'w', 'd'].entries()) {
      const load = (t ? [0xe8d14fcf, 0xe8d14fdf, 0xe8d14fef, 0xe8d145ff] : [0xe1d10e9f, 0xe1f10e9f, 0xe1910e9f, 0xe1b14e9f])[i];
      const store = (t ? [0xe8c12fc3, 0xe8c12fd3, 0xe8c12fe3, 0xe8c167f3] : [0xe1c13e92, 0xe1e13e92, 0xe1813e92, 0xe1a13e96])[i];
      exclusivePair(emit, data, prefix, suffix, mode, clear, load, store, i > 0);
    }
    for (const [i, suffix] of ['b', 'h', 'w'].entries()) {
      const load = (t ? [0xe8d14f8f, 0xe8d14f9f, 0xe8d14faf] : [0xe1d14c9f, 0xe1f14c9f, 0xe1914c9f])[i];
      const store = (t ? [0xe8c14f8f, 0xe8c14f9f, 0xe8c14faf] : [0xe1c1fc93, 0xe1e1fc93, 0xe181fc93])[i];
      const setup: Setup = r => { r[1] = data; };
      emit(prefix + 'plain-load-' + suffix, load, setup, 14, mode);
      emit(prefix + 'plain-store-' + suffix, store, setup, 14, mode);
      if (i > 0) {
        emit(prefix + 'plain-load-align', load, r => { r[1] = data + 1; }, 14, mode);
        emit(prefix + 'plain-store-align', store, r => { r[1] = data + 1; }, 14, mode);
      }
      emit(prefix + 'plain-load-page', load, r => { r[1] = data + 128; }, 14, mode, undefined, 1, 1);
      // The processor ignores the should-be-one fields of these accesses.
      const [loadField, storeField] = t ? [[0xf00, 0xf], [0xf00, 0xf]] : [[0xf], [0xf000]];
      for (const mask of loadField) for (const v of [0, 5]) emit(prefix + 'plain-load-sbo-' + suffix, (load & ~mask | v * (mask & -mask)) >>> 0, setup, 14, mode);
      for (const mask of storeField) for (const v of [0, 5]) emit(prefix + 'plain-store-sbo-' + suffix, (store & ~mask | v * (mask & -mask)) >>> 0, setup, 14, mode);
    }
  }
}
