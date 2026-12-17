import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import * as a64spec from '../../tools/a64spec.ts';
import type { Leaf } from '../../tools/a64spec.ts';

const { fail, Draws } = a64spec;
const ROOT = path.join(import.meta.dirname, '..', '..');
const argv = process.argv.slice(2);
if (argv.length < 1) fail('usage: node tests/difftest/gen.ts WORKDIR [sweep_n] [seed] [ONLY]');
const toInt = (s: string): number => {
  if (!/^\s*[+-]?\d+\s*$/.test(s)) fail(`gen: not an integer: ${s}`);
  return Number(s);
};
const [W] = argv;
const SWEEP = argv.length > 1 ? toInt(argv[1]) : 8000000;
const SEED = argv.length > 2 ? toInt(argv[2]) : 1;
const ONLY = argv.length > 3 ? argv[3].split(/[\s,]+/).filter(Boolean) : [];
// An input location from the environment; unset or missing is an error (a corpus built from fewer inputs would shrink the gate silently).
function need(name: string): string {
  const v = process.env[name];
  if (!v) fail(`RED: ${name} is not set`);
  if (!fs.existsSync(v)) fail(`RED: ${v} does not exist`);
  return v;
}
const REMILL = need('ARMUSER_REMILL_TESTS');    // the tests/AArch64 directory of a remill checkout
const CC = need('ARMUSER_CC');
const compiler = spawnSync(CC, ['--version'], { encoding: 'utf8' });
if (compiler.status !== 0 || !compiler.stdout.trim()) fail('gen: cannot identify the C compiler');
const target = process.env.ARMUSER_CC_ID?.includes('Clang') ? ['--target=aarch64-linux-gnu'] : [];
const CORPUS = need('ARMUSER_ELF_CORPUS');      // a directory of AArch64 ELF files
const sha256 = (b: Buffer): string => createHash('sha256').update(b).digest('hex');
const cmp = (a: string, b: string): number => (a < b ? -1 : a > b ? 1 : 0);   // code point order
const isFile = (p: string): boolean => { try { return fs.statSync(p).isFile(); } catch { return false; } };
const isDir = (p: string): boolean => { try { return fs.statSync(p).isDirectory(); } catch { return false; } };
const visible = (d: string): string[] => fs.readdirSync(d).filter((n) => !n.startsWith('.'));   // what the shell pattern * names
// ordered by content hash, not by name: the random draws below depend on the order of the libraries
const LIBS = visible(CORPUS).map((n) => path.join(CORPUS, n)).filter((p) => isFile(p) && fs.readFileSync(p).subarray(0, 4).equals(Buffer.from('\x7fELF', 'latin1')))
  .map((p) => ({ p, h: sha256(fs.readFileSync(p)) })).sort((a, b) => cmp(a.h, b.h)).map((x) => x.p);
if (!LIBS.length) fail(`RED: no ELF files in ${CORPUS}`);
const SPEC = process.env.ARMUSER_A64_SPEC || path.join(ROOT, 'build', 'ext', 'aarchmrs-Instructions.json');   // a pinned input of the build
if (!isFile(SPEC)) fail(`RED: ${SPEC} does not exist (a pinned input of the build; or set ARMUSER_A64_SPEC)`);
const K = 12, PER_FORM = 240;           // words per form, trials per form (single-instruction forms)
// A generator of its own for each hand list, word and form, so that adding a form or a word does not change what the others draw (a stream shared by all of them moves every later draw, and forms
// that only a random variant reaches would vanish from the corpus and fail the baseline).
const rng = (...key: (string | number)[]): a64spec.Draws => new Draws(`${SEED}|${key.join('|')}`);
fs.mkdirSync(W, { recursive: true });
const err = (s: string): void => { process.stderr.write(s); };
const hex8 = (w: number): string => w.toString(16).padStart(8, '0');
const u = (x: number): number => x >>> 0;

function elf_sections(file: string): Map<string, [number, Buffer]> {
  const d = fs.readFileSync(file);
  const shoff = Number(d.readBigUInt64LE(0x28)), shentsize = d.readUInt16LE(0x3a), shnum = d.readUInt16LE(0x3c), shstrndx = d.readUInt16LE(0x3e);
  const sec: [number, number, number, number, number][] = [];
  for (let i = 0; i < shnum; i++) {
    const o = shoff + i * shentsize;
    sec.push([d.readUInt32LE(o), d.readUInt32LE(o + 4), Number(d.readBigUInt64LE(o + 8) & 0xffffffffn), Number(d.readBigUInt64LE(o + 24)), Number(d.readBigUInt64LE(o + 32))]);
  }
  const stro = sec[shstrndx][3];
  const out = new Map<string, [number, Buffer]>();
  for (const [n, t, fl, off, size] of sec) {
    const end = d.indexOf(0, stro + n);
    if (end < 0) fail(`gen: a section name of ${file} has no end`);
    out.set(d.subarray(stro + n, end).toString('utf8'), [fl, t !== 8 ? d.subarray(off, off + size) : Buffer.alloc(0)]);
  }
  return out;
}

function words_of(b: Buffer): number[] {
  const out: number[] = [];
  for (let i = 0; i + 4 <= b.length; i += 4) out.push(b.readUInt32LE(i));
  return out;
}

const RESERVED = /\b[xw](18|26|27|30)\b|\blr\b/;
// EXCLUDED: what is not compared with the oracle, and why. Two treatments:
//  dropped and listed: single forms matching nondeterministic below, and dropped by excluded_seq (sequences reading TPIDR_EL0 / TPIDRRO_EL0); both are listed in skipped_nondet.tsv;
//  compared with a changed input: unaligned exclusive and ordered accesses (aligned address), msr FPCR single forms (only the bits the core implements).
// FPSR is compared in every bit after every case (cumulative flags, QC, mrs FPSR, msr FPSR), from a start value of 0 or with sticky bits already set (trial.h).
//  - mrs of TPIDR_EL0, TPIDRRO_EL0, CNTVCT_EL0, CNTPCT_EL0, also inside remill test bodies: the oracle's value is not a function of the inputs. macOS keeps the CPU number in TPIDR_EL0
//    (apple-oss-distributions/xnu libsyscall/os/tsd.h, _os_cpu_number: mrs TPIDR_EL0), so it changes when the thread migrates; measured: the remill TPIDR_EL0 sequence read 0x1006 where the run had started with 0x1008.
//  - mrs of CTR_EL0, MIDR_EL1, MPIDR_EL1, REVIDR_EL1 and the ID_*_EL1 / MVFR*_EL1 registers: the core declares its own CPU identity, the oracle's registers are the host's.
//  - mrs of DCZID_EL0: the core reports DZP = 1 (0x14, dc zva is not implemented, so guests do not use it); the oracle reports its own block size with DZP = 0.
//  - pac*, aut*, xpac*: the oracle executes FEAT_PAuth (signs x30/x17), the core treats them as NOPs like a CPU without PAuth.
//  - stxr, stlxr, stxp, stlxp alone: the result depends on the exclusive monitor left by an earlier case; they are covered in the ldxr/stxr and ldxp/stxp sequences (excl: lines below).
//  - wfi: macOS leaves SCTLR_EL1.nTWI = 0, so WFI at EL0 traps to EL1 and the oracle process dies with SIGILL (measured: a program that executes wfi exits with signal 4; yield, sev, sevl, wfe,
//    csdb and the unallocated hints run). Sail traps it the same way when SCTLR_EL1[16] == 0 (sail-arm commit 329d5009, arm-v8.5-a/model/aarch64.sail, AArch64_CheckForWFxTrap and system_hints,
//    SystemHintOp_WFI). Whether the trap exists is the choice of the operating system; the architecture lets WFI complete without waiting, so the core runs it as a NOP. wfe, sev, sevl and yield are compared.
//  - wfit: with a deadline in the future the oracle's WFIT traps to EL1 for the same reason as WFI and the process dies with SIGILL (measured: wfit with a deadline past the counter returns, with
//    any later one the process exits with signal 4), so whether it runs depends on the value of the counter. The core runs it as a NOP, like WFI. wfet always returns on the oracle and is compared.
//  - ldxr, ldaxr, stxr, stlxr, ldar, stlr with an unaligned address: compared with aligned addresses only (trial.h trial_fixup). ARMv8.0 faults on every one of them. The oracle implements
//    FEAT_LSE2 (ARMv8.4), under which ldxr, ldaxr, ldar and stlr inside one 16-byte granule are not an alignment fault, so for those the oracle and an ARMv8.0 core differ on an unaligned address.
//    stxr and stlxr fault on any unaligned address in both (AArch64_ExclusiveMonitorsPass checks alignment first, with no LSE2 relaxation); they are aligned for the same reason as the others, to keep the trial deterministic.
//    Source: rems-project/sail-arm (BSD-3-Clause-Clear) commit 329d5009fe33afcf6fa2cda0e52c1c1ed3d8a1d8, arm-v8.5-a/model/aarch64.sail, AArch64_CheckAlignment:
//    In that function the alignment check applies to every exclusive or ordered access without FEAT_LSE2, and with it only to an access that crosses a
//    16-byte granule; ldxr and stxr are exclusive accesses, ldaxr and stlxr are both, ldar and stlr are ordered. So without LSE2 an unaligned exclusive or ordered access faults.
//  - cas, casp, swp and the atomic load-and-operate instructions (FEAT_LSE) with an unaligned address: compared with aligned addresses only (trial.h trial_fixup), for the reason given
//    for ldxr above: they are atomic accesses, which fault on any unaligned address without FEAT_LSE2 and only across a 16-byte granule with it.
//  - msr FPCR single forms: the input register keeps only the bits the core implements (trial.h trial_fixup, which says what the oracle does with the others).
//    The remill sequences that write FPCR (inputs 0x400000 .. 0x4000000: RMode, FZ, DN) are compared as they are.
// ---------- the spec leaves: the feature of a word, the selection of a class-limited run ----------
type BucketCube = [number, number, Leaf];
const FEATURES = a64spec.core_features(ROOT);
const LEAVES = a64spec.load(SPEC, new Set(FEATURES))[1].filter((L) => L.inc.length);
// System instructions whose generic encoding lacks the feature of the selected register or operation (EXTRA in crates/core/src/features.rs).
const UNMARKED: [number, number, string][] = [
  [0xffffffe0, 0xd50b7c20, 'FEAT_DPB'], [0xffffffe0, 0xd50b7d20, 'FEAT_DPB2'],
  [0xfffff0ff, 0xd503405f, 'FEAT_DIT'], [0xffdfffe0, 0xd51b42a0, 'FEAT_DIT'],
];
const matches = (w: number, m: number, v: number): boolean => u(w & m) === v;
const popcount = (m: number): number => { let n = 0; for (; m; m = u(m & (m - 1))) n++; return n; };
const buckets: BucketCube[][] = Array.from({ length: 4096 }, () => []);
const cubes: BucketCube[] = [];
for (const l of LEAVES) for (const [m, v] of l.inc) cubes.push([m, v, l]);
cubes.sort(([m,, a], [n,, b]) => popcount(n) - popcount(m) || cmp(a.name, b.name));
for (const c of cubes) {
  const [m, v] = c;
  for (let i = 0; i < buckets.length; i++) if (!((i ^ (v >>> 20)) & (m >>> 20))) buckets[i].push(c);
}
function classify(w: number): Leaf | undefined {
  for (const [m, v, l] of buckets[w >>> 20]) if (matches(w, m, v)) return l;
  return undefined;
}
function field(l: Leaf, w: number, k: string): number {
  const range = l.fields.get(k);
  return range ? (w >>> range[0]) & (2 ** range[1] - 1) : -1;
}
const modes = new Map<Leaf, string[]>();
for (const l of LEAVES) {
  const keys = ['Q', 'size', 'sz', 'b5', 'sh', 'shift', 'option', 'S', 'hw', 'rot', 'cmode', 'immh'];
  // SIMD copies use imm5 for lane size and index. Conditional compares use it as data.
  if (l.group === 'simd_dp') keys.push('imm5');
  if (l.name === 'B_only_condbranch') keys.push('cond');
  if (l.group === 'control') keys.push('CRm', 'CRn', 'o0', 'op1', 'op2');
  modes.set(l, keys.filter((k) => l.fields.has(k)));
}
function form(l: Leaf, w: number): string {
  let name = l.name;
  for (const k of modes.get(l)!) {
    let x = field(l, w, k);
    // Element width is encoded by the highest set bit for immediate
    // shifts and the lowest set bit for lane operands.
    if (k === 'immh') x = 31 - Math.clz32(x);
    if (k === 'imm5') x = 31 - Math.clz32(x & -x);
    name += ' ' + k + '=' + x;
  }
  for (const k of ['Rn', 'Rd', 'Rt', 'Rs', 'Ra', 'Rm', 'Rt2']) {
    if (l.group !== 'simd_dp' && field(l, w, k) === 31) name += ' ' + k + '=31';
  }
  return name;
}
const reserved = (x: number): boolean => x === 18 || x === 26 || x === 27 || x === 30;
function unsafeOperands(l: Leaf, w: number): boolean {
  for (const k of ['Rn', 'Rd', 'Rt', 'Rs', 'Ra', 'Rm', 'Rt2']) {
    // V=1 in load/store encodings selects SIMD transfer registers.
    if (l.group === 'ldst' && (w & (1 << 26)) && (k === 'Rt' || k === 'Rt2')) continue;
    if (reserved(field(l, w, k))) return true;
  }
  const rn = field(l, w, 'Rn'), rt = field(l, w, 'Rt'), rt2 = field(l, w, 'Rt2');
  if (l.name.endsWith('_regoff') && rn !== 31 && rn === field(l, w, 'Rm')) return true;
  if (l.name.startsWith('CASP') && (reserved(rt + 1) || reserved(field(l, w, 'Rs') + 1))) return true;
  if (l.name.startsWith('LD') && rt2 >= 0 && rt === rt2) return true;
  return /(?:pre|post)$/.test(l.name) && rn !== 31 && (rn === rt || rn === rt2);
}
function nondeterministic(l: Leaf, w: number): boolean {
  if (/^(STL?X[RP]|WFI)/.test(l.name)) return true;
  if (/^(MRS|MSR)_/.test(l.name)) return !matches(w, 0xfffff0ff, 0xd503405f) &&
    ![0xd51b4200, 0xd51b42a0, 0xd51b4400, 0xd51b4420].includes(u(w & 0xffdfffe0));
  if (l.name.startsWith('SYS')) return (w & 31) === 31 ||
    ![0xd50b7c20, 0xd50b7d20, 0xd50b7b20, 0xd50b7520, 0xd50b7a20, 0xd50b7e20].includes(u(w & 0xffffffe0));
  return l.name.startsWith('HINT_') && [7, 8, 10, 12, 14, 24, 25, 26, 27, 28, 29, 30, 31].includes((w >>> 5) & 127);
}

function features_of(words: number[]): string[] {
  const out = new Set<string>();
  for (const w of words) {
    for (const [m, v, f] of UNMARKED) if (matches(w, m, v)) out.add(f);
    const l = classify(w);
    if (l) for (const f of a64spec.optional_features(l, FEATURES)) out.add(f);
  }
  return [...out].sort(cmp);
}
const selectorRe = new Map(ONLY.map((t) => [t, new RegExp(`^(?:${t})$`, 'i')]));
const selects = (tok: string, L: Leaf): boolean => L.feats.has(tok) || selectorRe.get(tok)!.test(L.name) || selectorRe.get(tok)!.test(L.name.split('_')[0]);
const SELECTED = LEAVES.filter((L) => ONLY.some((t) => selects(t, L)));
for (const t of ONLY) {
  if (!LEAVES.some((L) => selects(t, L)) && !UNMARKED.some(([, , f]) => f === t)) fail(`RED: the selector ${t} matches no leaf in scope`);
}
const selected = (w: number): boolean => !ONLY.length || SELECTED.includes(classify(w)!) || UNMARKED.some(([m, v, f]) => matches(w, m, v) && ONLY.includes(f));
if (ONLY.length) err(`only: ${SELECTED.length} of ${LEAVES.length} leaves in scope selected by ${ONLY.join(' ')}\n`);

// ---------- sources of candidate words ----------
const src = new Map<number, Set<string>>();            // word -> {'lib','remill','sweep'}
const tag = (w: number, t: string): void => {
  w = u(w);
  if (!src.has(w)) src.set(w, new Set());
  src.get(w)!.add(t);
};
for (const l of LIBS) {
  for (const [name, [fl, b]] of elf_sections(l)) {
    if (fl & 4 && !['.plt', '.init', '.fini'].includes(name)) for (const w of words_of(b)) tag(w, 'lib');
  }
}

// ---------- remill tests ----------
const strip_comments = (t: string): string => t.replace(/\/\*[^]*?\*\//g, ' ').replace(/\/\/[^\n]*/g, '');
const tests_S = strip_comments(fs.readFileSync(path.join(REMILL, 'Tests.S'), 'utf8'));
const macros = new Map<string, string>();
for (const m of tests_S.matchAll(/#define (TEST_INPUTS_FP\d+)((?:[^\n]*\\\n)*[^\n]*)/g)) macros.set(m[1], m[2].replaceAll('\\\n', ' '));
type RemillTest = [string, string, string, number, bigint[], string];
function parse_tests(): [string[], RemillTest[]] {
  const out: RemillTest[] = [];
  const files = visible(REMILL).map((d) => path.join(REMILL, d)).filter(isDir).flatMap((d) => visible(d).filter((n) => n.endsWith('.S')).map((n) => path.join(d, n))).sort(cmp);
  for (const f of files) {
    const t = strip_comments(fs.readFileSync(f, 'utf8'));
    const where = path.basename(path.dirname(f)) + '/' + path.basename(f);
    for (const m of t.matchAll(/TEST_BEGIN\(\s*(\w+)\s*,\s*(\w+)\s*,\s*(\d+)\s*\)\s*TEST_INPUTS\(([^]*?)\)\s*\n([^]*?)TEST_END/g)) {
      let [, isel, name, nargs, inputs, body] = m;
      for (const [k, v] of macros) inputs = inputs.replaceAll(k, v);
      const ins = [...inputs.matchAll(/0x[0-9a-fA-F]+|\b\d+\b/g)].map((x) => {
        if (/^0\d/.test(x[0])) fail(`gen: invalid number ${x[0]} in the inputs of ${name}`);
        return BigInt(x[0]) & (2n ** 64n - 1n);
      });
      for (const [a, r] of [['ARG1_64', 'x0'], ['ARG1_32', 'w0'], ['ARG2_64', 'x1'], ['ARG2_32', 'w1'], ['ARG3_64', 'x2'], ['ARG3_32', 'w2']]) body = body.replaceAll(a, r);
      out.push([where, isel, name, Number(nargs), ins, body]);
    }
    // tests without TEST_INPUTS
    for (const m of t.matchAll(/TEST_BEGIN\(\s*(\w+)\s*,\s*(\w+)\s*,\s*(\d+)\s*\)\s*\n(?!\s*TEST_INPUTS)([^]*?)TEST_END/g)) {
      out.push([where, m[1], m[2], Number(m[3]), [], m[4]]);
    }
  }
  return [files, out];
}
const [rfiles, rtests] = parse_tests();
err(`remill: ${rfiles.length} .S files, ${rtests.length} tests parsed\n`);
const tdir = W + '/remill';
fs.mkdirSync(tdir, { recursive: true });
const seqs: [string, string, bigint[], number[]][] = [];       // [isel, name, inputs, words]
const skipped_text = new Map<string, number>();
const count = (m: Map<string, number>, k: string, n = 1): void => { m.set(k, (m.get(k) ?? 0) + n); };
const assemble = (s: string, o: string) => spawnSync(CC, [...target, '-march=armv8.2-a+crypto+fp16', '-c', s, '-o', o], { encoding: 'utf8' });
// Encode raw scalar FMOV imm8 operands directly so the assembler does
// not interpret them as numeric floating-point values.
function portableBody(body: string): string {
  return body.replace(/^(\s*)fmov\s+([sd])(\d+),\s*-?#(0x[\da-f]+)\s*$/gm,
    (_, indent: string, size: string, reg: string, imm: string) => {
      if (Number(imm) > 255 || Number(reg) > 31) fail('invalid Remill FMOV: ' + body);
      const base = size === 'd' ? 0x1e601000 : 0x1e201000;
      return indent + '.inst 0x' + hex8(base | (Number(imm) << 13) | Number(reg));
    });
}
for (const [, isel, name, , ins, body] of rtests) {
  if (RESERVED.test(body) || /\bvec_data\b|\badrp\b|=/.test(body)) { count(skipped_text, 'reserved-reg/symbol:' + isel); continue; }
  if (/^\s*(bl|blr|br|ret|svc|brk|hlt|ldr\s+\w+\s*,\s*=)/m.test(body)) { count(skipped_text, 'control-flow-out:' + isel); continue; }
  const s = tdir + '/t.s';
  fs.writeFileSync(s, '.text\n' + portableBody(body) + '\n');
  const o = tdir + '/t.o';
  const r = assemble(s, o);
  if (r.error) fail(`gen: cannot run C compiler: ${r.error.message}`);
  if (r.status !== 0) fail(`gen: Remill assembly failed for ${isel} (${name}): ${r.stderr}`);
  const ws = words_of(elf_sections(o).get('.text')![1]);
  seqs.push([isel, name, ins, ws]);
  for (const w of ws) tag(w, 'remill');
}
const total = (m: Map<string, number>): number => [...m.values()].reduce((a, b) => a + b, 0);
err(`remill: ${seqs.length} runnable test bodies, ${total(skipped_text)} skipped (text)\n`);

// hand words for forms that the decoder accepts and no source above happens to contain
for (const base of [0x53001c00, 0x53003c00, 0x13001c00, 0x13003c00, 0x93401c00, 0x93403c00, 0x93407c00, 0xdac00800, 0x5ac00800, 0x9bc07c00, 0x9b407c00, 0x9b20fc00, 0x9ba0fc00, 0x1ac02800]) {
  const r_ = rng('hand', base);
  for (let i = 0; i < 12; i++) tag(base | r_.bits(10), 'hand');
}
for (const w of [0xd503241f, 0xd503245f, 0xd503249f, 0xd50324df]) tag(w, 'hand');
// forms with fixed zero or zr operands, so that the corpus does not depend on random register variants of other words to reach them
for (const w of [0x5400000e, 0x54000000, 0xb400001f, 0x3700001f, 0xd36db3ff, 0xd37fffff, 0xd2c00018, 0x9b211fff, 0xd1000282, 0xf10003e1]) tag(w, 'hand');
// every HINT number (yield, wfe, wfi, sev, sevl, csdb and the unallocated ones, which are NOPs); fmov Vd.D[1], Xn and fmov Xd, Vn.D[1]
for (let h = 0; h < 128; h++) tag(0xd503201f | (h << 5), 'hand');
for (const base of [0x9eae0000, 0x9eaf0000]) {
  const r_ = rng('hand', base);
  for (let i = 0; i < 12; i++) tag(base | r_.bits(10), 'hand');
}
// cache-maintenance forms (libffi's __clear_cache, libgcc's __aarch64_sync_cache_range): dsb and isb with every CRm (fences in both), dc cvau xt, ic ivau xt (the interpreter has no caches; both fault on an unmapped address, as on hardware)
for (let crm = 0; crm < 16; crm++) {
  tag(0xd503309f | (crm << 8), 'hand'); tag(0xd50330df | (crm << 8), 'hand');
}
for (let rt = 0; rt < 31; rt++) {
  tag(0xd50b7c20 | rt, 'hand'); tag(0xd50b7d20 | rt, 'hand');   // dc cvap, dc cvadp
  for (let i = 0; i < 2; i++) { tag(0xd50b7b20 | rt, 'hand'); tag(0xd50b7520 | rt, 'hand'); tag(0xd50b7a20 | rt, 'hand'); tag(0xd50b7e20 | rt, 'hand'); }   // dc cvau, ic ivau, dc cvac, dc civac
}
// scvtf, ucvtf, fcvtzs and fcvtzu with a fixed-point operand: every fraction width, in a general register (scale = 64 - fbits; a W register has 1 to 32 fraction bits, an X register 1 to 64) and in a
// SIMD register (immh:immb, from the 16-bit lanes to the 64-bit ones). These words are tagged fix: every one of them is run, where a form otherwise runs a dozen of its words.
for (const sf of [0, 1]) {
  for (const ftype of [0, 1]) {
    for (const base of [0x1e020000, 0x1e030000, 0x1e180000, 0x1e190000]) {
      const r_ = rng('fix', base, sf, ftype);
      for (let scale = sf ? 0 : 32; scale < 64; scale++) {
        const w = u(base | (sf << 31) | (ftype << 22) | (scale << 10) | r_.bits(10));
        tag(w, 'hand'); tag(w, 'fix');
      }
    }
  }
}
for (const head of [0x0f000400, 0x4f000400, 0x5f000400]) {
  for (const uu of [0, 0x20000000]) {
    for (const op of [0x1c, 0x1f]) {
      const r_ = rng('fix', head, uu, op);
      for (let immhb = 8; immhb < 128; immhb++) {
        const w = u(head | uu | (immhb << 16) | (op << 11) | r_.bits(10));
        tag(w, 'hand'); tag(w, 'fix');
      }
    }
  }
}
// msr DIT, #0 and #1 (the stub of difftest.cpp clears DIT before each trial and returns it with NZCV, so the bit is compared), mrs Xt, DIT and msr DIT, Xt with every register
for (const w of [0xd503405f, 0xd503415f]) tag(w, 'hand');
for (let rt = 0; rt < 32; rt++) { tag(0xd53b42a0 | rt, 'hand'); tag(0xd51b42a0 | rt, 'hand'); }
// mrs Xt, FPSR and msr FPSR, Xt with every register
for (let rt = 0; rt < 32; rt++) { tag(0xd53b4420 | rt, 'hand'); tag(0xd51b4420 | rt, 'hand'); }
function simd_sweep(base: number, ...fields: [number, number][]): void {
  const r_ = rng('hand', u(base));
  const combo = fields.map(() => 0);
  for (;;) {   // every combination, the last field varying fastest
    let w = u(base | r_.bits(10));
    fields.forEach(([pos], i) => { w = u(w | (combo[i] << pos)); });
    tag(w, 'hand');
    let i = fields.length - 1;
    while (i >= 0 && ++combo[i] === 1 << fields[i][1]) combo[i--] = 0;
    if (i < 0) break;
  }
}
for (const q of [0x0e000000, 0x4e000000]) {
  for (const uu of [0, 0x20000000]) {
    const b = q | uu;
    simd_sweep(b | 0x00200800, [22, 2], [12, 5]);                        // two-register miscellaneous
    simd_sweep(b | 0x00300800, [22, 2], [12, 5]);                        // across lanes
    simd_sweep(b | 0x00200400, [22, 2], [11, 5]);                        // three same
    simd_sweep(b | 0x00200000, [22, 2], [12, 4]);                        // three different
    simd_sweep((b ^ 0x0e000000) | 0x0f000400, [19, 4], [16, 3], [11, 5]); // shift by immediate
  }
}
for (const uu of [0, 0x20000000]) {
  const b = 0x5e000000 | uu;
  simd_sweep(b | 0x00200800, [22, 2], [12, 5]);                            // scalar two-register miscellaneous
  simd_sweep(b | 0x00200400, [22, 2], [11, 5]);                            // scalar three same
  simd_sweep(b | 0x00200000, [22, 2], [12, 4]);                            // scalar three different
  simd_sweep(b | 0x01000400, [19, 4], [16, 3], [11, 5]);                   // scalar shift by immediate
}
for (const q of [0, 0x40000000]) {
  for (const op of [0, 0x20000000]) {
    for (let cmode = 0; cmode < 16; cmode++) {
      for (const imm8 of [0, 0xff]) {                                      // abc at bits 18:16, defgh at bits 9:5
        tag(0x0f000400 | q | op | (cmode << 12) | ((imm8 >> 5) << 16) | ((imm8 & 31) << 5) | rng('hand', 0x0f000400, q, op, cmode, imm8).bits(5), 'hand');
      }
    }
  }
}
// acquire/release and exclusive loads (single forms): ldar/stlr/ldxr/ldaxr, b/h/w/x
for (const base of [0x08dffc00, 0x089ffc00, 0x085f7c00, 0x085ffc00]) {   // ldar stlr ldxr ldaxr
  for (let sz = 0; sz < 4; sz++) {
    const r_ = rng('hand', base, sz);
    for (let i = 0; i < 4; i++) tag(base | (sz << 30) | r_.bits(10), 'hand');
  }
}
function spec_samples(L: Leaf, n = 32): number[] {
  const r_ = rng('spec', L.name), cubes = L.inc.slice(0, 64), out: number[] = [];
  const fixed = [0x00000000, 0xffffffff, 0x55555555, 0xaaaaaaaa];
  for (let i = 0; i < n * 8; i++) {
    if (out.length >= n) break;
    const [m, v] = cubes[i % cubes.length];
    const q = Math.floor(i / cubes.length);
    const w = u(v | ((q < fixed.length ? fixed[q] : r_.bits(32)) & ~m));
    if (!out.includes(w)) out.push(w);
  }
  return out;
}
for (const L of LEAVES) for (const w of spec_samples(L)) tag(w, 'spec');
function add_variants(w: number): void {
  const v = u((w & ~0x3ff) | rng('mut', w).bits(10));
  tag(v, 'mut');
  if (u(w & 0xfff80000) === 0xd5080000) return;   // dc/ic with Xt = xzr: the address 0 faults natively in every trial (no oracle data)
  for (const x of [u((w & ~0x1f) | 31), u((w & ~0x3e0) | (31 << 5))]) {   // Rt/Rd = zr and Rn = sp/zr: forms of their own, not left to the random draw above
    tag(x, 'mut');
  }
}
const firsthand = ['lib', 'hand', 'spec'];
for (const w of [...src.keys()].filter((w) => firsthand.some((t) => src.get(w)!.has(t)))) add_variants(w);
const hexWords = (s: string): number[] => s.split(/\s+/).filter(Boolean).map((x) => parseInt(x, 16));
const sweep = rng('sweep');
for (let i = 0; i < SWEEP; i++) {
  const w = sweep.bits(32);
  if (classify(w)) tag(w, 'sweep');
}
const baselineWords = fs.readFileSync(path.join(import.meta.dirname, 'baseline_words.tsv'), 'utf8').trimEnd().split('\n');
for (const line of baselineWords) tag(parseInt(line.split('\t')[0], 16), 'baseline');
const all = a64spec.load(SPEC, null)[1].flatMap((l) => l.allc);
const holes = rng('unallocated');
if (!ONLY.length) for (let i = 0; i < 256; i++) {
  const w = u((holes.bits(32) & 0xe1ffffff) | 0x02000000);
  if (classify(w) || all.some(([m, v]) => matches(w, m, v))) fail('allocated reserved sample');
  tag(w, 'unallocated');
}
const byform = new Map<string, number[]>();
const cf_forms = new Map<string, number>(), nondet_forms = new Map<string, number>();
const remillForms = new Set<string>(), other = new Set<string>();
for (const w of [...src.keys()].sort((a, b) => a - b)) {
  if (!selected(w)) continue;
  const l = classify(w);
  if (!l && !src.get(w)!.has('unallocated')) continue;
  if (l && /(_exception|_branch_reg|^BL_|^DRPS_|^ERET_)/.test(l.name)) { count(cf_forms, l.name); continue; }
  if (l && nondeterministic(l, w)) { count(nondet_forms, l.name); continue; }
  if (l && unsafeOperands(l, w)) continue;
  const f = l ? form(l, w) : 'unallocated';
  if (!byform.has(f)) byform.set(f, []);
  byform.get(f)!.push(w);
  if (src.get(w)!.has('remill')) remillForms.add(f);
  if (!src.get(w)!.has('remill') || src.get(w)!.size > 1) other.add(f);
}
err(`remill-only instruction forms: ${[...remillForms].filter((f) => !other.has(f)).join(', ') || 'none'}\n`);

// branch / literal-load words get a short body so both outcomes stay inside it; x28 records whether the branch was taken.
function branchseq(w: number): number[] | null {
  let nw: number;
  if (u(w & 0xff000010) === 0x54000000) nw = u((w & ~(0x7ffff << 5)) | (2 << 5));
  else if (u(w & 0x7e000000) === 0x34000000) nw = u((w & ~(0x7ffff << 5)) | (2 << 5));
  else if (u(w & 0x7e000000) === 0x36000000) nw = u((w & ~(0x3fff << 5)) | (2 << 5));
  else if (u(w & 0xfc000000) === 0x14000000) nw = u((w & ~0x3ffffff) | 2);
  else if (u(w & 0x3b000000) === 0x18000000) nw = u((w & ~(0x7ffff << 5)) | (2 << 5));
  else return null;
  return [0xd280001c, nw, 0xd280003c, 0xd503201f];
}

let lines: string[] = [];
const forms_list: [string, number, number][] = [];
const formNames = [...byform.keys()].sort(cmp);
const firstSource = (w: number): boolean => ['lib', 'remill', 'hand'].some((t) => src.get(w)!.has(t));
const tags = (w: number): string => [...src.get(w)!].sort(cmp).join('+');
for (const f of formNames) {
  const ws = byform.get(f)!;
  const pref = ws.filter(firstSource), rest = ws.filter((w) => !firstSource(w));
  const r_ = rng('pick', f);
  r_.shuffle(pref); r_.shuffle(rest);
  let pick = [...pref.slice(0, K / 2), ...rest].slice(0, K);
  if (pick.length < K) pick = [...pick, ...pref.slice(K / 2)].slice(0, K);
  if (f === 'unallocated') pick = ws;
  if (f.includes('_ldapstl_unscaled Rn=31')) {
    const width = 1 << (pick[0] >>> 30);
    if (pick.every((w) => ((w >>> 12) & (width - 1)) !== 0)) {
      const w = u((pick[0] & ~(0x1ff << 12)) | (width << 12));
      if (form(classify(w)!, w) !== f) fail(`gen: no aligned encoding for ${f}`);
      tag(w, 'aligned'); pick.push(w);
    }
  }
  pick.push(...ws.filter((w) => (src.get(w)!.has('fix') || src.get(w)!.has('baseline')) && !pick.includes(w)));
  const leaf = classify(pick[0]);
  let target = leaf?.group === 'ldst' || f.startsWith('SYS_') ? PER_FORM * 3 : PER_FORM;
  if (/^(?:F(?!MOV)|[SU]CVTF|[SU]Q|SUQADD|USQADD)/.test(f)) target *= 4;

  const reps = Math.max(1, Math.ceil(target / (pick.length * 20)));
  for (const w of pick) {
    const seq = branchseq(w), kind = seq === null ? 'single' : 'seq';
    for (let i = 0; i < (kind === 'single' ? reps : 1); i++) lines.push(`${kind}\t${f}\t${tags(w)}\t${leaf?.name ?? f}\t${(seq ?? [w]).map(hex8).join(' ')}\t`);
  }
  forms_list.push([f, ws.length, pick.length]);
}
const is_fp_mn = (t: string): boolean => /^(F|[SU]CVTF)/.test(t);
const nan_lines: string[] = [], nan_ineligible: string[] = [];
for (const f of formNames) {
  if (!is_fp_mn(f)) continue;
  const words = byform.get(f)!, l = classify(words[0])!;
  if (/^(?:[SU]CVTF_.*_float2|FMOV_[SHDV].*_float2int)/.test(l.name) || !l.fields.has('Rn')) {
    nan_ineligible.push(f); continue;
  }
  const seen = new Set<number>();
  for (const w of [words[0], ...words.filter((x) => src.get(x)!.has('baseline'))]) {
    let nw = w, nsrc = 0;
    for (const k of ['Rd', 'Rn', 'Rm', 'Ra']) {
      const range = l.fields.get(k);
      if (!range || (k === 'Rd' && /_float2(int|fix)$/.test(l.name))) continue;
      const [s, width] = range;
      const reg = k === 'Rd' ? 0 : ++nsrc;
      nw = u((nw & ~((2 ** width - 1) << s)) | (reg << s));
    }
    if (seen.has(nw) || classify(nw) !== l || form(l, nw) !== f) continue;
    seen.add(nw);
    nan_lines.push(`nan\t${f} [nan]\tnan\t${l.name}\t${hex8(nw)}\t${nsrc}`);
  }
  if (!seen.size) nan_ineligible.push(f);
}
lines.push(...nan_lines);
// FPCR lines (kind fpcr, forms "... [fpcr]", trial.h kFpcr): the picked words of every floating-point form again, run under each FPCR value of the list instead of 0.
// FMOV, FABS and the like are among them: they must ignore the register.
const reads_fpcr = (t: string): boolean => is_fp_mn(t) || t.split(' ')[0].startsWith('BF');
const fpcr_lines = [...new Set(lines)].filter((l) => l.startsWith('single\t') && reads_fpcr(l.split('\t')[3])).map((l) => {
  const f = l.split('\t');
  return `fpcr\t${f[1]} [fpcr]\tfpcr\t${f[3]}\t${hex8(parseInt(f[4], 16))}\t`;
});
lines.push(...fpcr_lines);
err(`fpcr lines: ${fpcr_lines.length} (${new Set(fpcr_lines.map((l) => l.split('\t')[1])).size} forms)\n`);
err(`nan lines: ${nan_lines.length} (FP forms without a NaN source operand or not rewritable: ${nan_ineligible.length})\n`);
fs.writeFileSync(W + '/nan_ineligible.tsv', nan_ineligible.join('\n') + '\n');
// ldxr/stxr sequences (kind seq, forms "excl:..."): the pointer comes from sp (inside the window, 16-aligned), so the exclusive access is aligned and mapped.
// Success path, all acquire/release combinations and sizes; a second store-exclusive after a successful one must fail (monitor cleared); clrex between must fail; a CAS retry loop (cbnz back) that only terminates when stxr can succeed.
function asm(text: string): number[] {
  const s_ = tdir + '/x.s', o_ = tdir + '/x.o';
  fs.writeFileSync(s_, '.text\n' + text + '\n');
  const r_ = assemble(s_, o_);
  if (r_.status !== 0) fail('excl asm failed: ' + text + r_.stderr);
  return words_of(elf_sections(o_).get('.text')![1]);
}
const flat = (body: string): string => body.replaceAll('\n', '; ').replace(/^[; ]+|[; ]+$/g, '');
const seqLine = (form: string, kind: string, body: string): string => `seq\t${form}\t${kind}\t${flat(body)}\t${asm(body).map(hex8).join(' ')}\t`;
let excl_n = 0;
for (const [sfx, R] of [['b', 'w'], ['h', 'w'], ['', 'w'], ['', 'x']]) {
  for (const ld of ['ldxr', 'ldaxr']) {
    for (const st of ['stxr', 'stlxr']) {
      const nm = `${ld}${sfx}+${st}${sfx} ${R}`;
      const pre = `add x2, sp, #0\n${ld}${sfx} ${R}1, [x2]\n`;
      for (const [kind, body] of [['ok', pre + `add ${R}1, ${R}1, #1\n${st}${sfx} w3, ${R}1, [x2]\n`],
        ['twice', pre + `${st}${sfx} w3, ${R}1, [x2]\n${st}${sfx} w4, ${R}5, [x2]\n`],
        ['clrex', pre + `clrex\n${st}${sfx} w3, ${R}1, [x2]\n`]]) {
        lines.push(seqLine(`excl:${nm} ${kind}`, 'excl', body)); excl_n++;
      }
    }
  }
  for (const [ld, st] of [['ldxr', 'stxr'], ['ldaxr', 'stlxr']]) {
    const body = `add x2, sp, #0\n1:\n${ld}${sfx} ${R}1, [x2]\nadd ${R}1, ${R}1, #1\n${st}${sfx} w3, ${R}1, [x2]\ncbnz w3, 1b\n`;
    lines.push(seqLine(`excl:${ld}${sfx} loop ${R}`, 'excl', body)); excl_n++;
  }
}
// the pairs: ldxp/ldaxp then stxp/stlxp on a 16-aligned address, the same four sequences
for (const R of ['w', 'x']) {
  for (const ld of ['ldxp', 'ldaxp']) {
    for (const st of ['stxp', 'stlxp']) {
      const nm = `${ld}+${st} ${R}`;
      const pre = `add x2, sp, #0\n${ld} ${R}1, ${R}5, [x2]\n`;
      for (const [kind, body] of [['ok', pre + `add ${R}1, ${R}1, #1\n${st} w3, ${R}1, ${R}5, [x2]\n`],
        ['twice', pre + `${st} w3, ${R}1, ${R}5, [x2]\n${st} w4, ${R}6, ${R}7, [x2]\n`],
        ['clrex', pre + `clrex\n${st} w3, ${R}1, ${R}5, [x2]\n`]]) {
        lines.push(seqLine(`excl:${nm} ${kind}`, 'excl', body)); excl_n++;
      }
    }
  }
  for (const [ld, st] of [['ldxp', 'stxp'], ['ldaxp', 'stlxp']]) {
    const body = `add x2, sp, #0\n1:\n${ld} ${R}1, ${R}5, [x2]\nadd ${R}1, ${R}1, #1\n${st} w3, ${R}1, ${R}5, [x2]\ncbnz w3, 1b\n`;
    lines.push(seqLine(`excl:${ld} loop ${R}`, 'excl', body)); excl_n++;
  }
}
err(`excl sequences: ${excl_n}\n`);
// ret xN (control flow into the body, kind seq, forms "ctl:ret xN"): the target is computed by adr, so the oracle and the interpreter land on the same word; x28 records which word ran (0: the ret ended the body, which is what a ret to x30 does; 1: fell through; 2: the landing word).
// A ret that always jumps to x30 (the interpreter's sentinel: it ends the body with x28 = 0) is RED here.
let ctl_n = 0;
for (let r_ = 0; r_ < 30; r_++) {
  if ([18, 26, 27, 28].includes(r_)) continue;
  const body = `adr x${r_}, 1f\nmovz x28, #0\nret x${r_}\nmovz x28, #1\n1: movz x28, #2\n`;
  lines.push(seqLine('ctl:ret xN', 'ctl', body)); ctl_n++;
}
err(`ctl sequences: ${ctl_n}\n`);
// remill tests: one form per ISel name
for (const [isel, name, ins, ws] of seqs) lines.push(`seq\tremill:${isel}\tremill\t${name}\t${ws.map(hex8).join(' ')}\t${ins.map((x) => x.toString(16)).join(' ')}`);
const line_words = (l: string): number[] => hexWords(l.split('\t')[4]);
function excluded_seq(line: string): boolean {   // EXCLUDED above: a sequence that reads TPIDR_EL0 / TPIDRRO_EL0
  const f = line.split('\t');
  if (f[0] !== 'seq') return false;
  return hexWords(f[4]).some((w) => u(w & 0xffdfffc0) === 0xd51bd040);   // d51bd040 / d51bd060: TPIDR_EL0 / TPIDRRO_EL0 (bit 21 = mrs)
}
let kept = lines.filter((l) => !excluded_seq(l));
const seq_dropped = new Map<string, number>();
for (const l of lines) if (excluded_seq(l)) count(seq_dropped, l.split('\t')[1]);
err(`sequences dropped (EXCLUDED: oracle-specific sysreg value): ${lines.length - kept.length}\n`);
if (ONLY.length) kept = kept.filter((l) => line_words(l).some(selected));   // single and nan lines hold selected words already; a sequence stays when one of its words is selected
lines = kept.map((l) => l + '\t' + features_of(line_words(l)).join(' '));
if (!lines.length) fail('RED: the corpus is empty');
fs.writeFileSync(W + '/corpus.tsv', lines.join('\n') + '\n');
fs.writeFileSync(W + '/corpus.inputs', `seed\t${SEED}\nselectors\t${ONLY.join(' ')}\ncompiler\t${compiler.stdout.trim().split(/\r?\n/)[0]}\ncorpus_sha256\t${sha256(fs.readFileSync(W + '/corpus.tsv'))}\nspec_sha256\t${sha256(fs.readFileSync(SPEC))}\n`);
fs.writeFileSync(W + '/forms.tsv', 'encoding\twords_available\twords_picked\n' + forms_list.map(([f, n, k]) => `${f}\t${n}\t${k}\n`).join(''));
const sortedEntries = (m: Map<string, number>): [string, number][] => [...m].sort((a, b) => cmp(a[0], b[0]));
fs.writeFileSync(W + '/skipped_nondet.tsv', sortedEntries(nondet_forms).map(([f, n]) => `${f}\t${n}\n`).join('') + sortedEntries(seq_dropped).map(([f, n]) => `seq:${f}\t${n}\n`).join(''));
fs.writeFileSync(W + '/skipped_cf.tsv', sortedEntries(cf_forms).map(([f, n]) => `${f}\t${n}\n`).join(''));
fs.writeFileSync(W + '/remill_skipped.tsv', sortedEntries(skipped_text).map(([k, v]) => `skip\t${k}\t${v}\n`).join(''));
err(`forms ${forms_list.length}, corpus lines ${lines.length}\n`);
