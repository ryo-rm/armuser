import type { Both, FpInput } from './gen-vfp.ts';
import type { Emit } from './gen.ts';
import { field } from './gen-vfp-operands.ts';

const splits = [4, 8, 12, 32, 64, 124];
const faultBank: FpInput = d => {
  for (let j = 0; j < d.length; ++j) d[j] = 0xa080604020406080n + BigInt(j) * 0x0101010101010101n;
  return 0;
};

export function transfers(both: Both, data: number): void {
  for (const load of [0,1]) for (const double of [false,true]) {
    const flags = load << 20 | Number(double) << 8;
    for (const mode of [0xec800000, 0xeca00000, 0xed200000]) {
      const db = Boolean(mode & 1 << 24);
      for (const retry of [1,5]) {
        both('list-fault-' + (retry === 1 ? 'translation' : 'permission'), mode | flags | 0x10a20, (r,mem,i) => {
          r[1] = data + 128 - splits[i % splits.length] + (db ? 128 : 0);
          for (let j = 0; j < mem.length; ++j) mem[j] = j * 0x01010101;
        }, faultBank, 12, retry);
      }
      for (const [first,count] of double ? [[0,0],[31,1],[16,16],[0,17],[15,2],[31,2]] :
        [[0,0],[31,1],[16,16],[0,32],[1,32]]) {
        const w = field(mode | flags | 0x10a00, first, 12, 22, double) | count << Number(double);
        const valid = count > 0 && count + first <= 32 && (!double || count <= 16);
        both(valid ? 'list-edge' : 'refused-list', w, r => { r[1] = data + (db ? count * (double ? 8 : 4) : 0); });
      }
      if (double) both('refused-x', mode | flags | 0x1fb05, r => { r[1] = data + 32; });
      for (const base of [1,13]) {
        both('unaligned-list', mode | flags | base << 16 | 0xa04, (r,_,i) => { r[base] = data + (db ? 16 : 0) + 1 + i % 3; });
      }
    }
    both('unaligned-scalar', 0xed810a00 | flags, (r,_,i) => { r[1] = data + 1 + i % 3; });
    if (load) for (const up of [false,true]) for (const imm of [0,255]) {
      both('literal-edge', 0xed1f0a00 | flags | Number(up) << 23 | imm, (r,_,i) => {
        // Aim the aligned PC base close to the page edge in either ISA (bias differs by four).
        r[15] = 0x30000000 + (up ? 4096 - 12 - imm * 4 : (imm ? imm * 4 : 4096) - 8) + 4 * (i % 3);
      });
    }
    for (const rt of [0,13,14,15]) {
      for (const reg of [0,15,16,31]) {
        for (const lane of double ? [0,1] : [0]) {
          const word = field(0xee000a10 | flags | rt << 12 | lane << 21, reg, 16, 7, double);
          both(rt === 15 ? 'refused-word' : 'word-edge', word);
        }
      }
      for (const rt2 of [0,13,14,15]) for (const reg of double ? [0,31] : [0,30,31]) {
        const word = field(0xec400a10 | flags | rt << 12 | rt2 << 16, reg, 0, 5, double);
        const bad = rt === 15 || rt2 === 15 || load && rt === rt2 || !double && reg === 31;
        both(bad ? 'refused-pair' : 'pair-edge', word);
      }
    }
  }
  both('refused-status', 0xeee1fa10);
  for (const rt of [0,13,14]) for (const read of [0,1]) both('status-edge', 0xeee10a10 | read << 20 | rt << 12);
}

const predicated: FpInput = d => {
  d[2] = 0x4080000000000000n; // S5=4, S7=1, S9=2: VMLA gives 6, VADD gives 3.
  d[3] = 0x3f80000000000000n;
  d[4] = 0x4000000000000000n;
  return 0;
};

export function predicates(emit: Emit, both: Both, data: number): void {
  for (const [name,w] of [['add',0xee732aa4],['mla',0xee432aa4]] as const) {
    for (let cond = 0; cond < 14; ++cond) {
      emit('v-' + name + (cond ? '-cond-' + cond : '-eq'), w & 0xfffffff, undefined, cond, undefined, predicated, 32);
    }
    emit('t-v-' + name + '-it', w, undefined, 14, 'slots-0', predicated, 32);
  }
  both('status-pair', 0xeee11a10, (r,_,i) => { r[1] = i < 32 ? 1 << i : ~(1 << (i - 32)); },
    undefined, 64, 0, [0xeef12a10]);
  both('status-sticky', 0xeee11a10, (r,_,i) => { r[1] = [0,1,2,4,8,16,128,1 << 27,0x0800009f][i % 9]; },
    d => { predicated(d,0); d[4] = 0x7f80001100000000n; return 0; }, 18, 0, [0xeef12a10,0xee732aa4,0xeef13a10]);
  for (const w of [0xeec32ae4, 0xeda12a04]) both('unallocated', w);
  for (const w of [0xfe432aa4,0xfec32ae4,0xfef82a64,0xfefc2ae4]) {
    emit('t-v-refused-it', w, undefined, 14, 'slots-0', predicated, 32);
  }
  for (const load of [0,1]) {
    emit('v-scalar-guard', 0x0d810a00 | load << 20, r => { r[1] = data + 128; }, 0, undefined, predicated, 12);
  }
  // An actual ITE selects between a load from the guard and VADD. Keep EQ false for the load.
  emit('t-v-skip-load', 0xbf0c, r => { r[1] = data + 128; }, 14, 'outside', predicated, 12, 0, [0xed910a00,0xee732aa4]);
  emit('t-v-skip-store', 0xbf0c, r => { r[1] = data + 128; }, 14, 'outside', predicated, 12, 0, [0xed810a00,0xee432aa4]);
  // The two following instructions see the compare's flags through the guest VMRS.
  const compare: FpInput = (d,i) => { predicated(d,i); if (i & 1) d[2] = d[4]; return 0; };
  emit('v-compare-next', 0x0ef42a64, undefined, 14, undefined, compare, 12, 0, [0xeef1fa10,0x03a00031]);
  emit('t-v-compare-next', 0xeef42a64, undefined, 14, 'outside', compare, 12, 0, [0xeef1fa10,0xbf08,0x2031]);
}

// Even-length v6 lists cannot distinguish pairing from a leading singleton on odd lists.
// Cross both register parities and every word boundary, including a fault inside the last D.
export function pairBoundaries(both: Both, data: number): void {
  for (const double of [false,true]) for (const first of [0,1]) for (const count of [5,6]) {
    const size = double ? 8 : 4;
    const words = count * size / 4;
    for (const mode of [0xec810000,0xeca10000,0xed2d0000]) for (const load of [0,1]) {
      const db = Boolean(mode & 1 << 24);
      const w = field(mode | load << 20 | Number(double) << 8 | 0xa00 | words, first, 12, 22, double);
      for (const retry of [1,5]) {
        both('list-fault-pairs-' + (retry === 1 ? 'translation' : 'permission'), w, (r,mem,i) => {
          r[db ? 13 : 1] = data + 128 - 4 * (i + 1) + (db ? 4 * words : 0);
          for (let j = 0; j < mem.length; ++j) mem[j] = j * 0x01010101;
        }, faultBank, words - 1, retry);
      }
    }
  }
}

// VMRS exposes FZ16 even when the tracer's VFP regset omits it. Add the two
// smallest subnormals with FZ16 and FZ varied independently, then read the flags.
export function flushControls(both: Both): void {
  for (const double of [false,true]) {
    both('status-flush-' + (double ? 'double' : 'single'), 0xeee11a10, (r,_,i) => {
      r[1] = (i & 1) << 19 | (i >>> 1) << 24;
    }, d => {
      d[3] = d[4] = 1n << 32n;
      d[19] = d[20] = 1n;
      return 0;
    }, 4, 0, [0xeef12a10,0xee732aa4 | Number(double) << 8,0xeef13a10]);
  }
}
