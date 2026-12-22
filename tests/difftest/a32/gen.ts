// Fixed-width little-endian corpus: instruction, r0..r15, user CPSR and 32 words of data.
// Follow selectors repair data/fetch (1/2), continue IT (3), add after VMSR (4), or repair a permission fault (5).
// v8 adds uninterrupted exclusive sequences (6), captured at a final breakpoint.
// v12 adds Thumb hints, IT blocks across every condition and position, and PC operands.
// v16 adds scalar floating point in IT blocks and system-space words with should-be-one fields that are not one.
// v15 adds half-precision floating point.
// v14 adds the cryptographic and CRC32 instructions.
// v13 widens a row to seven successor words and adds control flow inside IT blocks and short sequences.
// v11 selector 7 captures one access across a read-only page, without repair.
// v5 appends the VFP regset. v6 also appends the count and words of up to three successive instructions.
import { neon } from './gen-neon.ts';
import { vfp, type FpInput } from './gen-vfp.ts';
import { thumb } from './gen-thumb.ts';
import { media } from './gen-media.ts';
import { extra } from './gen-v11.ts';
import { observations } from './gen-v12.ts';
import { controlFlow } from './gen-v13.ts';
import { sequences } from './gen-v13-seq.ts';
import { crypto } from './gen-v14.ts';
import { system } from './gen-v14-system.ts';
import { dotProduct } from './gen-v14-dot.ts';
import { scalar as halfScalar, vector, vectorStatus, systemSpace } from './gen-v15.ts';
import { scalarInIt, sbo } from './gen-v16.ts';
import { dsp } from './gen-dsp.ts';
import fs from 'node:fs';
import path from 'node:path';
import { createHash } from 'node:crypto';
import { Draws } from '../../../tools/a64spec.ts';

const dir = process.argv[2];
if (!dir) throw new Error('usage: node gen.ts DIRECTORY');
const v16 = process.argv[3] === '--v16';
const v15 = v16 || process.argv[3] === '--v15';
const v14 = v15 || process.argv[3] === '--v14';
const v13 = v14 || process.argv[3] === '--v13';
const v12 = v13 || process.argv[3] === '--v12';
const v11 = v12 || process.argv[3] === '--v11';
const v10 = v11 || process.argv[3] === '--v10';
const v9 = v10 || process.argv[3] === '--v9';
const legacy = process.argv[3] === '--v4';
const v6 = !legacy && process.argv[3] !== '--v5';
const pc = 0x30000100, data = 0x31000f80;
fs.mkdirSync(dir, { recursive: true });
const output = fs.openSync(path.join(dir, 'corpus.bin'), 'w');
const hash = createHash('sha256');
const slots = v13 ? 7 : 3;
const stride = legacy ? 204 : v6 ? 480 + 4 * (slots - 3) : 464;
const block = Buffer.allocUnsafe(stride * 1024);
let used = 0;
const forms: string[] = [];
function flush(): void {
  const bytes = block.subarray(0, used);
  fs.writeFileSync(output, bytes);
  hash.update(bytes);
  used = 0;
}
const edge = [0, 1, 0xffffffff, 0x7fffffff, 0x80000000, 0x80000001, 0x55555555, 0xaaaaaaaa];
export type Setup = (r: number[], mem: number[], trial: number, flags: number) => void;
export type Emit = typeof emit;
export type Cell = { it: number; nzcv: number };
function emit(name: string, word: number, setup?: Setup, condition = 14, itMode?: string, fp?: FpInput, count = 12, retry = 0, next: readonly number[] = [], vary?: (trial: number) => number,
  cells?: (trial: number, bits: (k: number) => number) => Cell | undefined): void {
  const rng = new Draws('a32-v2|' + name + '|' + word + '|' + condition);
  // Keep the untouched data window fixed across the rounding trials of one arithmetic instruction.
  const background = fp ? Array.from({ length: 32 }, () => rng.bits(32)) : undefined;
  for (let i = 0; i < count; ++i) {
    const r = Array.from({ length: 16 }, (_, j) => fp || i < edge.length ? edge[(i + j) % edge.length] : rng.bits(32));
    const mem = background?.slice() ?? Array.from({ length: 32 }, () => rng.bits(32));
    r[15] = pc;
    let flags = (((i < 8 ? i * 0x30000000 : rng.bits(32)) & 0xf0000000) | (rng.bits(32) & 0x080f0000)) >>> 0;
    setup?.(r, mem, i, flags);
    if (v10 && name.includes('dsp-') && i < 16) flags = (flags & 0xf0000000) | i << 16 | (i >> 3) << 27;
    // Vary the encoded literal as well as the source registers.
    let encoding = vary?.(i) ?? word;
    if (name.startsWith('dp-imm-')) encoding = (word & ~255) | (i < 8 ? edge[i] & 255 : rng.bits(8));
    if (name === 'wide' && i >= 8) encoding = (word & ~0xf0fff) | rng.bits(4) << 16 | rng.bits(12);
    let psr = 0x10;
    let instruction = condition << 28 | encoding;
    let follow = retry;
    if (itMode) {
      r[15] += (i & 1) * 2;
      const wide = (encoding >>> 0) > 65535;
      instruction = wide ? encoding << 16 | encoding >>> 16 : encoding;
      let it = 0;
      if (i >= 4 && itMode !== 'outside') {
        it = itMode.endsWith('last') ? 8 : [1, 2, 4, 8][i % 4];
        it |= (i & 1) << 4;
        if (itMode.startsWith('fault')) flags = it & 16 ? flags & ~0x40000000 : flags | 0x40000000;
      }
      if (itMode === 'pair-pass') {
        it = 4; // ITT EQ, both exclusive operations execute.
        flags |= 0x40000000;
      }
      if (itMode === 'pass') {
        it = 0x18;
        flags &= ~0x40000000;
      }
      if (itMode.startsWith('slots-')) {
        const cond = Number(itMode.slice(6));
        const mask = cond === 14 ? 1 << (i % 4) : 1 + ((i + (word & 1) * 8) % 15);
        it = cond << 4 | mask;
      }
      // v8 placed every SIMD data instruction in IT. Exercise both ordinary
      // execution and placement (including failed predicates) in v9.
      if (v9 && itMode === 'slots-0' && name.startsWith('t-neon-') && i % 8 < 4) it = 0;
      if (itMode === 'compare-next') {
        it = 0x0c; // ITE EQ: CMP changes Z before the NE slot.
        flags |= 0x40000000;
        follow = 3;
      }
      if (itMode === 'repair-data' || itMode === 'repair-fetch') {
        it = 8;
        flags |= 0x40000000;
        follow = itMode === 'repair-data' ? 1 : 2;
        if (follow === 2) r[15] = 0x32000ffe;
      }
      const cell = cells?.(i, k => rng.bits(k));
      if (cells) {
        it = cell?.it ?? 0;
        if (cell) flags = (flags & 0x0fffffff | cell.nzcv) >>> 0;
      }
      psr |= 32 | (it & 3) << 25 | (it & 252) << 8;
    }
    if (name === 't-v-skip-load' || name === 't-v-skip-store') flags &= ~0x40000000;
    if (name.endsWith('v-short-vector')) follow = 4;
    const words = [instruction >>> 0, ...r, flags | psr, ...mem, follow];
    if (!legacy) {
      const d = mem.map((x,j) => BigInt(x >>> 0) << 32n | BigInt((mem[(j+1)%32] ^ j) >>> 0));
      const fpscr = fp ? fp(d,i) : ((i & 3) << 22 | (i & 15) << 28 | (i % 2 ? 0x9f : 0));
      for (const value of d) words.push(Number(value & 0xffff_ffffn),Number(value >> 32n));
      words.push(fpscr);
      if (v6) {
        if (next.length > slots) throw new Error('too many successor instructions');
        words.push(next.length);
        for (let j = 0; j < slots; ++j) {
          const w = next[j] ?? 0;
          words.push(itMode && (w >>> 0) > 65535 ? w << 16 | w >>> 16 : w);
        }
      }
    }
    if (words.length * 4 !== stride) throw new Error('invalid input length');
    for (const x of words) used = block.writeUInt32LE(x >>> 0, used);
    if (used === block.length) flush();
    // Fix coverage at the encoding-template level, including condition, S and addressing bits.
    forms.push(name + '/' + ((itMode ? word : condition << 28 | word) >>> 0).toString(16).padStart(8, '0'));
  }
}

// Tests and compares have S=1 and Rd=0. MOV/MVN have Rn=0. Register-controlled shifts exclude PC in all four fields.
for (let op = 0; op < 16; op++) {
  const test = op >= 8 && op < 12;
  for (const s of test ? [1] : [0, 1]) {
    const base = op << 21 | s << 20 | (op === 13 || op === 15 ? 0 : 1 << 16);
    for (const rotate of [0, 1, 8, 15]) emit('dp-imm-' + op, base | 1 << 25 | rotate << 8 | 0x81);
    for (let kind = 0; kind < 4; kind++) {
      for (const n of [0, 1, 31]) emit('dp-shift-' + op, base | n << 7 | kind << 5 | 2);
      emit('dp-regshift-' + op, base | 3 << 8 | kind << 5 | 0x12,
        (r, _m, i) => { r[3] = [0, 1, 31, 32, 33, 64, 255, 256, 257, 511, 512, 17][i]; });
    }
  }
}
for (let cond = 0; cond < 15; ++cond) emit('condition-' + cond, 0x02800001, undefined, cond);
for (const imm of [0, 0xff, 0x53a1, 0xffff]) {
  for (const base of [0x03000000, 0x03400000]) emit('wide', base | (imm & 0xf000) << 4 | (imm & 0xfff));
}
// No PC in multiplies, distinct halves in long multiplies, unused accumulate field zero.
for (const base of [0x00000392, 0x00201392, 0x00810392, 0x00c10392]) {
  for (const s of [0, 1]) emit('mul', base | s << 20);
}
for (const base of [0x00000390, 0x00200392, 0x00810390, 0x00c10391]) {
  emit('mul-alias', base);
}
emit('ldr-base-dest', 0x05911000, r => { r[1] = data + 4; });
emit('ldm-base-dest', 0x08900003, r => { r[0] = data + 4; });
emit('read-pc', 0x01a0000f);
emit('add-pc', 0x028f0008);
for (const w of [0x01a0f000, 0x012fff10, 0x012fff30]) {
  emit('exchange', w, (r, _m, i) => { r[0] = pc + (i % 2 ? 13 : 16); });
}
for (const off of [0, 3, 0xfffffc]) {
  for (const link of [0, 1]) {
    emit('branch', 0x0a000000 | link << 24 | off);
    emit('blx-imm', 0x0a000000 | link << 24 | off, undefined, 15);
  }
}
// Select a base that puts the pre-indexed access in the observed window even for a large offset.
function registerOffset(x: number, kind: number, amount: number, flags: number): number {
  switch (kind) {
    case 0: return x << amount;
    case 1: return amount === 0 ? 0 : x >>> amount;
    case 2: return x >> (amount || 31);
    case 3: return amount === 0 ? (flags >>> 29 & 1) << 31 | x >>> 1 : x >>> amount | x << (32 - amount);
    default: throw new Error('invalid shift kind');
  }
}

// Distinct base, index and destination. No writeback to PC, no P=0,W=1 translation forms,
// no PC byte/halfword transfer or PC offset. All access spans fit the observed data.
for (const [p, w] of [[0, 0], [1, 0], [1, 1]]) {
  for (const u of [0, 1]) for (const l of [0, 1]) {
    const base = p << 24 | u << 23 | w << 21 | l << 20 | 1 << 16;
    for (const byte of [0, 1]) {
      emit('single-imm', 0x04000000 | base | byte << 22 | 3, r => { r[1] = data + 64; });
      for (let k = 0; k < 4; ++k) for (const amount of [0, 1, 7, 31]) {
        emit('single-reg', 0x06000000 | base | byte << 22 | amount << 7 | k << 5 | 2,
          (r, _mem, i, flags) => {
            // Vary sign and bit zero independently so ASR #1 and ROR #1 also differ.
            const x = (0x800000a7 ^ (i & 2) << 30 ^ i << 10 ^ (i & 1)) >>> 0;
            const offset = registerOffset(x, k, amount, flags);
            r[2] = x;
            r[1] = data + 60 - (p ? (u ? offset : -offset) : 0);
          });
      }
    }
    // S:H=01 is halfword; signed byte and halfword are loads only.
    for (const kind of l ? [1, 2, 3] : [1]) for (const imm of [0, 1]) {
      emit('extra', base | imm << 22 | 0x90 | kind << 5 | 2, (r, _m, i) => { r[1] = data + 64 + (i & 1); r[2] = 4; });
    }
  }
}
// Nonempty lists, aligned base, no user-bank/exception return, no unknown writeback overlaps.
for (let mode = 0; mode < 4; mode++) for (const l of [0, 1]) for (const w of [0, 1]) {
  for (const list of [0x0173, 0x4000, 0x1011]) {
    emit('multiple', 0x080d0000 | mode << 23 | w << 21 | l << 20 | list, r => { r[13] = data + 64; });
  }
}
emit('stm-base-first', 0x08a1000a, r => { r[1] = data + 64; });
for (const w of [0x0591f000, 0x08b18000]) {
  emit('load-pc', w, (r, mem, i) => { r[1] = data; mem[0] = pc + (i % 2 ? 9 : 8); });
}
emit('stm-pc', 0x08818000, r => { r[1] = data; });
emit('str-pc', 0x0581f000, r => { r[1] = data; });
emit('literal', 0x051f0008); // Load the instruction itself.
emit('nop', 0x0320f000);
emit('nop-hint', 0x0320f009);
emit('svc', 0x0f000000, r => { r[7] = 6; r[0] = 0xffffffff; }); // EABI close(-1) returns -EBADF.
emit('undefined', 0x07f000f0); // UDF #0
emit('data-fault', 0x05910000, r => { r[1] = 0; });
emit('store-fault', 0x05810000, r => { r[1] = 0; });
emit('alignment-fault', 0x08910005, r => { r[1] = data + 1; });
emit('second-word-fault', 0x08900003, r => { r[0] = data + 124; });
media(emit, data);
thumb(emit, pc, data);
if (!legacy) vfp(emit, data, v6, process.argv[3] === '--v7' || process.argv[3] === '--v8' || v9);
if (process.argv[3] === '--v8' || v9) neon(emit, data);
if (v10) dsp(emit);
if (v11) extra(emit, data);
if (v12) observations(emit, data);
if (v13) {
  controlFlow(emit, data);
  sequences(emit, data);
}
if (v14) {
  crypto(emit);
  system(emit, data);
  dotProduct(emit);
}
if (v15) {
  halfScalar(emit, data);
  vector(emit);
  vectorStatus(emit);
  systemSpace(emit, data);
}
if (v16) {
  scalarInIt(emit, data);
  sbo(emit);
}
flush();
fs.closeSync(output);
const index = forms.join('\n') + '\n';
fs.writeFileSync(path.join(dir, 'forms.txt'), index);
fs.writeFileSync(path.join(dir, 'corpus.inputs'), hash.digest('hex') + '  corpus.bin\n' +
  createHash('sha256').update(index).digest('hex') + '  forms.txt\n');
