import type { Emit, Setup } from './gen.ts';

export function thumb(emit: Emit, pc: number, data: number): void {
  const t = (name: string, word: number, setup?: Setup, it = 'any') => emit('t-' + name, word, setup, 14, it);
  const base: Setup = r => { r[1] = data + 48; r[2] = 4; r[13] = data + 64; };
  const shifts: Setup = (r, _mem, i) => { r[2] = [0, 1, 31, 32, 33, 64, 255, 256, 257, 511, 512, 17][i]; };
  const target: Setup = (r, _mem, i) => { r[2] = pc + (i & 1 ? 13 : 16); };
  const stackPc: Setup = (r, mem, i) => { r[13] = data + 64; mem[17] = pc + (i & 1 ? 13 : 16); };
  for (const op of [0, 1, 2]) for (const count of [0, 1, 31]) t('shift', op << 11 | count << 6 | 8);
  for (const op of [0x1800, 0x1a00, 0x1c00, 0x1e00]) t('add-sub', op | 0x88);
  for (const op of [0x2000, 0x2800, 0x3000, 0x3800]) t('imm8', op | 0x81);
  for (let op = 0; op < 16; ++op) t('alu', 0x4010 | op << 6, shifts);
  for (const op of [0x4488, 0x4588, 0x4688, 0x4678, 0x4468, 0x4485]) t('high', op);
  t('mov-pc', 0x4697, target, 'last');
  for (const op of [0x4710, 0x4790]) t('exchange', op, target, 'last');
  for (const op of [0xa001, 0xa801, 0xb002, 0xb082]) t('address', op);
  for (const op of [0xb208, 0xb248, 0xb288, 0xb2c8, 0xba08, 0xba48, 0xbac8]) t('unary', op);
  t('literal', 0x4800);
  for (let op = 0; op < 8; ++op) t('single-reg', 0x5088 | op << 9, base);
  for (const op of [0x6048, 0x6848, 0x7048, 0x7848, 0x8048, 0x8848, 0x9001, 0x9801]) t('single-imm', op, base);
  for (const op of [0xc105, 0xc903, 0xc906, 0xb505, 0xbc05]) t('multiple', op, base);
  t('pop-pc', 0xbd01, stackPc, 'last');
  for (const op of [0xb100, 0xb108, 0xb3f8, 0xb900, 0xb908, 0xbbf8]) t('compare-branch', op, undefined, 'outside');
  for (const op of [0xe002, 0xe7fc]) t('branch', op, undefined, 'last');
  for (let cond = 0; cond < 14; ++cond) t('conditional', 0xd001 | cond << 8, undefined, 'outside');
  for (const cond of [0, 1, 10, 13, 14]) for (let mask = 1; mask < 16; ++mask) {
    if (cond !== 14 || (mask & (mask - 1)) === 0) t('it', 0xbf00 | cond << 4 | mask, undefined, 'outside');
  }
  for (const op of [0xbf00, 0xbf90, 0xf3af8000, 0xf3af8009]) t('hint', op);
  t('svc', 0xdf00, r => { r[7] = 6; r[0] = 0xffffffff; }, 'any');
  // Linux reserves Thumb UDF #1 for software breakpoints under ptrace.
  for (const op of [0xde42, 0xf7f0a001]) t('undefined', op, undefined, 'outside');
  t('data-fault', 0x6808, r => { r[1] = 0; }, 'fault');
  t('data-fault', 0xe9d10300, r => { r[1] = 0; }, 'fault');
  t('store-fault', 0xe9c10300, r => { r[1] = 0; }, 'fault');
  t('data-fault', 0xe8d1f002, r => { r[1] = 0; r[2] = 0; }, 'fault-last');
  t('store-fault', 0x6008, r => { r[1] = 0; }, 'fault');
  t('second-word-fault', 0xc803, r => { r[0] = data + 124; }, 'fault');

  for (const op of [0, 1, 2, 3, 4, 8, 10, 11, 13, 14]) for (const flags of [0, 1]) {
    const rns = [2, 3].includes(op) ? [1, 15] : [1];
    const rds = flags && [0, 4, 8, 13].includes(op) ? [0, 15] : [0];
    for (const rn of rns) for (const rd of rds) {
      const fields = op << 21 | flags << 20 | rn << 16 | rd << 8;
      for (const imm of [0x81, 0x181, 0x281, 0x381, 0x400, 0x481, 0xc81]) {
        t('modified', 0xf0000000 | fields | (imm & 0x800) << 15 | (imm & 0x700) << 4 | imm & 255);
      }
      for (let k = 0; k < 4; ++k) for (const amount of [0, 1, 31]) {
        t('shifted', 0xea000002 | fields | k << 4 | (amount & 3) << 6 | (amount & 28) << 10);
      }
    }
  }
  for (const op of [0xf2010003, 0xf2a10003, 0xf20f0004, 0xf2af0004, 0xf24a30cd, 0xf2c17034,
    0xeb0d0d82, 0xf10d0d08, 0xf2ad0d08, 0xea4f000d]) t('wide', op);
  for (const mode of ['outside', 'pass']) {
    for (let k = 0; k < 4; ++k) for (const s of [0, 1]) t('regshift-' + mode, 0xfa01f002 | k << 21 | s << 20, shifts, mode);
    for (const op of [2, 3, 4, 7]) t('regshift-' + mode, 0x4010 | op << 6, shifts, mode);
  }
  for (const op of [0xfb01f002, 0xfb013002, 0xfb013012, 0xfb821003, 0xfba21003, 0xfbc21003, 0xfbe21003, 0xfbe21063,
    0xfb001002, 0xfb820103, 0xfb91f0f2, 0xfbb1f0f2]) t('multiply-divide', op);
  for (const op of [0xf3411047, 0xf3c11047, 0xf3611047, 0xf36f1047, 0xfa91f081, 0xfa91f091, 0xfa91f0a1, 0xfa91f0b1, 0xfab1f081]) t('bits', op);
  for (let kind = 0; kind < 6; ++kind) for (const rn of [1, 15]) for (let rot = 0; rot < 4; ++rot) {
    t('extend', 0xfa00f082 | kind << 20 | rn << 16 | rot << 4);
  }
  for (const op of [0xf000b802, 0xf7ffbffa, 0xf000f802, 0xf7fffffa, 0xf000e802, 0xf7ffeffa]) t('wide-branch', op, undefined, 'last');
  for (let cond = 0; cond < 14; ++cond) t('wide-conditional', 0xf0008002 | cond << 22, undefined, 'outside');
  for (const op of [0xe8d1f002, 0xe8d1f012, 0xe8dff002, 0xe8dff012]) {
    t('table', op, (r, mem) => { base(r, mem, 0, 0); r[2] = 3; mem[12] = 0x09070301; mem[13] = 0x010b0502; }, 'last');
  }
  for (const kind of [0, 1, 2, 3, 4, 5, 17, 19]) {
    const prefix = 0xf8010000 | kind << 20;
    for (const suffix of [0x800004, 0x0904, 0x0b04, 0x0c04, 0x0d04, 0x0e04, 0x0f04, 2, 0x12, 0x22, 0x32]) {
      t('wide-single', prefix | suffix, base);
    }
    if (kind & 1) for (const up of [0, 1]) t('wide-literal', prefix | 0xe0004 | up << 23);
  }
  t('wide-load-pc', 0xf8d1f000, (r, mem, i) => { r[1] = data; mem[0] = pc + (i & 1 ? 9 : 8); }, 'last');
  for (const mode of [0xe8600000, 0xe9400000, 0xe9600000]) for (const up of [0, 1]) for (const load of [0, 1]) {
    t('dual', mode | up << 23 | load << 20 | 0x10302, base);
  }
  t('dual-literal', 0xe9df0301);
  for (const op of [0xe8800000, 0xe8900000, 0xe9000000, 0xe9100000]) for (const wb of [0, 1]) {
    t('wide-multiple', op | wb << 21 | 0x10105, base);
  }
  t('single-push', 0xf84d0d04, base);
  t('single-pop', 0xf85d0b04, base);
  t('single-pop-pc', 0xf85dfb04, (r, mem, i) => { r[13] = data; mem[0] = pc + (i & 1 ? 13 : 16); }, 'last');
  t('wide-push', 0xe92d4011, base);
  t('wide-pop', 0xe8bd8001, stackPc, 'last');
  for (const cond of Array.from({ length: 15 }, (_, i) => i)) {
    for (const word of [0x2000, 0x2001]) t('slots-' + cond, word, undefined, 'slots-' + cond);
  }
  t('compare-next', 0x2800, (r, _, i) => { r[0] = i & 1; }, 'compare-next');
  t('predicated-fault', 0x6808, r => { r[1] = 0; });
  t('undefined-it', 0xde42, undefined, 'last');
  t('add-pc', 0x4497, r => { r[2] = 8; }, 'last');
  t('bx-pc', 0x4778, undefined, 'outside');
  for (const word of [0xc103, 0xc106]) t('stm-overlap', word, base);
  for (const word of [0xf8d11000, 0xe8910003, 0xe8810003, 0xe9d11200]) t('base-alias', word, base);
  for (const word of [0xf000a002, 0xf0008802, 0xf400a002, 0xf4008802]) t('conditional-j', word, undefined, 'outside');
  for (const word of [0xf20d0004, 0xf10d0004, 0xf11d0004, 0xf1ad0004, 0xf1bd0004, 0xf2400d01, 0xfa01fd02,
    0xf3af8010, 0xf3af8012, 0xf3af8016, 0xf3610d07, 0xfb81d203, 0xe9d1d300, 0xf891d001, 0xea4f0d0d,
    0xea010d0d, 0xeb0d0d32, 0xeb010d02]) t('v8', word, base);
  for (const word of [0xeb0d0002, 0xeb1d0002, 0xebad0002, 0xebbd0002]) {
    for (const shift of [0, 0x30]) t('sp-shift', word | shift, base);
  }
  t('table-sp', 0xe8ddf002, (r, mem) => { r[13] = data; r[2] = 2; mem[0] = 0x04030201; }, 'last');
  for (const word of [0x6008, 0x6808, 0x8008, 0x8808]) t('unaligned', word, r => { r[1] = data + 1; });
  // Vary the alignment of the load address and of the loaded branch target independently.
  t('unaligned-pc', 0xf8d1f001, (r, mem) => { r[1] = data; mem[0] = pc << 8; mem[1] = pc >>> 24; }, 'outside');
  for (const word of [0xf8dff01c, 0xf851f022]) {
    t('load-target', word, (r, mem, i) => { r[1] = data - 4; r[2] = 1; mem[0] = pc + 8 + i % 4; }, 'last');
  }
  for (const word of [0xe8e10302, 0xe8f10302]) {
    t('dual-retry', word, r => { r[1] = data + 124; }, 'repair-data');
  }
  t('fetch-retry', 0xf2400007, undefined, 'repair-fetch');
}
