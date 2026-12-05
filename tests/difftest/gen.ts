// gen.ts WORKDIR : builds WORKDIR/corpus.tsv for difftest from (1) a random sweep filtered by the core's decoder, (2) the .text of the AArch64 ELF corpus files,
// (3) remill tests/AArch64 (instruction words and whole test bodies with their TEST_INPUTS), (4) samples of every spec leaf of an optional feature of the core's
// feature list, and of the base leaves the other sources do not reach (the Arm AARCHMRS JSON; their encodings are too sparse for the sweep). Forms = llvm-mc operand signatures.
// The last column of a corpus line names the optional features its words belong to; difftest compares the line only on a host CPU that has them.
// usage: node tests/difftest/gen.ts WORKDIR DIFFTEST_BIN [sweep_n] [seed] [ONLY]
//   ONLY (may be empty): selectors separated by spaces or commas. The corpus then holds only the forms of the selected spec leaves: a selector is a feature name
//   (FEAT_LSE), or a regular expression that matches a whole leaf name (LDADD_64_memop) or a whole leaf mnemonic (ldadd.*, frint.*), ignoring case.
//   The generator is the same; the selection drops the other words before they are disassembled, and the sequences that hold no selected word.
// The corpus is a function of its inputs, the seed and the selectors: the draws are those of Draws (tools/a64spec.ts).
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import * as a64spec from '../../tools/a64spec.ts';
import type { Leaf } from '../../tools/a64spec.ts';

const { fail, Draws } = a64spec;
const ROOT = path.join(import.meta.dirname, '..', '..');
const argv = process.argv.slice(2);
if (argv.length < 2) fail('usage: node tests/difftest/gen.ts WORKDIR DIFFTEST_BIN [sweep_n] [seed] [ONLY]');
const toInt = (s: string): number => {
  if (!/^\s*[+-]?\d+\s*$/.test(s)) fail(`gen: not an integer: ${s}`);
  return Number(s);
};
const [W, BIN] = argv;
const SWEEP = argv.length > 2 ? toInt(argv[2]) : 8000000;
const SEED = argv.length > 3 ? toInt(argv[3]) : 1;
const ONLY = argv.length > 4 ? argv[4].split(/[\s,]+/).filter(Boolean) : [];
// An input location from the environment; unset or missing is an error (a corpus built from fewer inputs would shrink the gate silently).
function need(name: string): string {
  const v = process.env[name];
  if (!v) fail(`RED: ${name} is not set`);
  if (!fs.existsSync(v)) fail(`RED: ${v} does not exist`);
  return v;
}
const REMILL = need('ARMUSER_REMILL_TESTS');    // the tests/AArch64 directory of a remill checkout
const MC = need('ARMUSER_LLVM_MC');             // llvm-mc of LLVM 24.0.0git, named by its hash in tests/difftest/run.sh; form signatures are its text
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

function sh(cmd: string, args: string[], input?: string): string {
  const r = spawnSync(cmd, args, { input, encoding: 'utf8', maxBuffer: 2 ** 31 - 1 });
  if (r.error) fail(`gen: ${cmd} did not run: ${r.error.message}`);
  return r.stdout;
}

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

// ---------- disassembly (llvm-mc, +all) ----------
const ENC = /^\t(\S+)(?:\t(.*?))?\s*\/\/ encoding: \[0x(..),0x(..),0x(..),0x(..)\]/;
const mcBytes = (w: number): string => `0x${(w & 255).toString(16).padStart(2, '0')} 0x${((w >>> 8) & 255).toString(16).padStart(2, '0')} 0x${((w >>> 16) & 255).toString(16).padStart(2, '0')} 0x${(w >>> 24).toString(16).padStart(2, '0')}\n`;
function dis(words: Iterable<number>): Map<number, string> {
  const res = new Map<number, string>();
  const out = sh(MC, ['--disassemble', '--triple=aarch64', '--mattr=+all', '--show-encoding'], [...words].map(mcBytes).join(''));
  for (const line of out.split('\n')) {
    const m = ENC.exec(line);
    if (m) res.set(parseInt(m[6] + m[5] + m[4] + m[3], 16), (m[1] + ' ' + (m[2] ?? '')).trim());
  }
  return res;
}

const COND = '(eq|ne|hs|lo|mi|pl|vs|vc|hi|ls|ge|lt|gt|le|al|cs|cc)';
const COND_END = new RegExp(', ' + COND + '$');
function partition(s: string, sep: string): [string, string] {
  const i = s.indexOf(sep);
  return i < 0 ? [s, ''] : [s.slice(0, i), s.slice(i + sep.length)];
}
function sig(text: string): string {
  let [mn, ops] = partition(text, ' ');
  ops = ops.replace(/\b([xw])(?:\d+)\b/g, '$1');
  ops = ops.replace(/\b([bhsdqv])\d+\b/g, '$1');
  ops = ops.replace(/#(?:0x0|0)(?![0-9a-fx.])/g, '#0');
  ops = ops.replace(/#(?!0\b)[^,\]\s}]+/g, '#i');
  ops = ops.replace(/\[\d+\]/g, '[i]');
  ops = ops.replace(COND_END, ', cc');
  return (mn + ' ' + ops).trim();
}

const RESERVED = /\b[xw](18|26|27|30)\b|\blr\b/;
// EXCLUDED: what is not compared with the oracle, and why. Two treatments:
//  dropped and listed: single forms matching NONDET below, and dropped by excluded_seq (sequences reading TPIDR_EL0 / TPIDRRO_EL0); both are listed in skipped_nondet.tsv;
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
const NONDET = /\b(TPIDR_EL0|TPIDRRO_EL0|CNTVCT_EL0|CNTPCT_EL0|CTR_EL0|DCZID_EL0|MIDR_EL1|MPIDR_EL1|REVIDR_EL1|ID_[A-Z0-9_]+_EL1|MVFR[0-9]_EL1|S3_0_C0_C[0-7]_[0-7])\b|^(stxr|stlxr)[bh]?\s|^(stxp|stlxp)\s|^wfi$|^wfit\s|^(paci|auti|xpac)\w*$/;
const CF = /^(bl|blr|br|ret|svc|hvc|smc|brk|hlt|eret)\b/;
const regnums = (s: string): number[] => [...s.matchAll(/\b[xwbhsdq](\d+)\b/g)].map((m) => Number(m[1]));
function unpredictable(text: string): boolean {
  const [mn, ops] = partition(text, ' ');
  const b = /\[(x\d+|sp)(?:[,\]])/.exec(ops);
  if (b && (/\]!/.test(ops) || /\],/.test(ops)) && b[1].startsWith('x')) {
    const base = Number(b[1].slice(1));
    const pre = ops.slice(0, ops.indexOf('['));
    if (regnums(pre).includes(base) && !/^(st|prf)/.test(mn)) return true;
    if (regnums(pre).includes(base) && mn.startsWith('st')) return true;   // store with writeback and rt == rn is CONSTRAINED UNPREDICTABLE too
  }
  if (/^(ldp|ldnp|ldpsw|ldxp|ldaxp)/.test(mn)) {
    const r = [...(ops.includes('[') ? ops.slice(0, ops.indexOf('[')) : ops).matchAll(/\b[xwsdq](\d+)\b|\b[xw]zr\b/g)].map((m) => m[1] || '31');   // xzr/wzr = register 31
    if (r.length >= 2 && r[0] === r[1]) return true;
  }
  return false;
}

// ---------- the spec leaves: the feature of a word, the selection of a class-limited run ----------
type BucketCube = [number, number, Leaf];
const FEATURES = a64spec.core_features(ROOT);
const LEAVES = a64spec.load(SPEC, new Set(FEATURES))[1].filter((L) => L.inc.length);
// [mask, value, leaf] of the leaves' cubes, by bits 28:25 of the word.
function by_bucket(leaves: Leaf[]): BucketCube[][] {
  const t: BucketCube[][] = Array.from({ length: 16 }, () => []);
  for (const L of leaves) for (const [m, v] of L.inc) for (let b = 0; b < 16; b++) if (!(((b * 2 ** 25) ^ v) & m & u(15 * 2 ** 25))) t[b].push([m, v, L]);
  return t;
}
const FEATURE_LEAVES = LEAVES.filter((L) => a64spec.optional_features(L, FEATURES).length);
const feature_cubes = by_bucket(FEATURE_LEAVES);
// System instructions whose generic encoding lacks the feature of the selected register or operation (EXTRA in crates/core/src/features.rs).
const UNMARKED: [number, number, string][] = [
  [0xffffffe0, 0xd50b7c20, 'FEAT_DPB'], [0xffffffe0, 0xd50b7d20, 'FEAT_DPB2'],
  [0xfffff0ff, 0xd503405f, 'FEAT_DIT'], [0xffdfffe0, 0xd51b42a0, 'FEAT_DIT'],
];
const matches = (w: number, m: number, v: number): boolean => u(w & m) === v;
// The optional features of the list that the words belong to, sorted.
function features_of(words: number[]): string[] {
  const out = new Set<string>();
  for (const w of words) for (const [m, v, f] of UNMARKED) if (matches(w, m, v)) out.add(f);
  for (const w of words) for (const [m, v, L] of feature_cubes[(w >>> 25) & 15]) if (matches(w, m, v)) for (const f of a64spec.optional_features(L, FEATURES)) out.add(f);
  return [...out].sort(cmp);
}
const selectorRe = new Map(ONLY.map((t) => [t, new RegExp(`^(?:${t})$`, 'i')]));
const selects = (tok: string, L: Leaf): boolean => L.feats.has(tok) || selectorRe.get(tok)!.test(L.name) || selectorRe.get(tok)!.test(L.name.split('_')[0]);
const SELECTED = LEAVES.filter((L) => ONLY.some((t) => selects(t, L)));
for (const t of ONLY) {
  if (!LEAVES.some((L) => selects(t, L)) && !UNMARKED.some(([, , f]) => f === t)) fail(`RED: the selector ${t} matches no leaf in scope`);
}
const selected_cubes = by_bucket(SELECTED);
const selected = (w: number): boolean => !ONLY.length || selected_cubes[(w >>> 25) & 15].some(([m, v]) => matches(w, m, v)) || UNMARKED.some(([m, v, f]) => matches(w, m, v) && ONLY.includes(f));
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
const asm_fail = new Map<string, number>(), skipped_text = new Map<string, number>();
const count = (m: Map<string, number>, k: string, n = 1): void => { m.set(k, (m.get(k) ?? 0) + n); };
const assemble = (s: string, o: string) => spawnSync(MC, ['-triple=aarch64', '-mattr=+all', '-filetype=obj', s, '-o', o], { encoding: 'utf8' });
for (const [, isel, name, , ins, body] of rtests) {
  if (RESERVED.test(body) || /\bvec_data\b|\badrp\b|=/.test(body)) { count(skipped_text, 'reserved-reg/symbol:' + isel); continue; }
  if (/^\s*(bl|blr|br|ret|svc|brk|hlt|ldr\s+\w+\s*,\s*=)/m.test(body)) { count(skipped_text, 'control-flow-out:' + isel); continue; }
  const s = tdir + '/t.s';
  fs.writeFileSync(s, '.text\n' + body + '\n');
  const o = tdir + '/t.o';
  const r = assemble(s, o);
  if (r.status !== 0) { count(asm_fail, isel); continue; }
  const ws = words_of(elf_sections(o).get('.text')![1]);
  seqs.push([isel, name, ins, ws]);
  for (const w of ws) tag(w, 'remill');
}
const total = (m: Map<string, number>): number => [...m.values()].reduce((a, b) => a + b, 0);
err(`remill: ${seqs.length} runnable test bodies, ${total(asm_fail)} asm failures, ${total(skipped_text)} skipped (text)\n`);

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
// AdvSIMD classes swept over every value of their opcode-like fields (decode() filters out the unallocated ones, so each leaf the decoder accepts is reached at every size and Q, and the shifts and
// immediates at their zero values, which a random draw seldom picks): two-register miscellaneous, across lanes, three same, three different, scalar forms of the first and third, shift by immediate
// (immh:immb = esize is a shift of 0 for the left shifts), modified immediate (imm8 = 0 and a random one).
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
// every leaf of an optional feature: 32 words from its cubes, the free bits all zero, all one, alternating, then random (registers 0 and 31, both ends of every field)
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
for (const L of FEATURE_LEAVES) for (const w of spec_samples(L)) tag(w, 'spec');
// ---------- register-field variants of lib/remill words (reaches rare forms that 8M random words miss, e.g. uxtb) ----------
function add_variants(w: number): void {
  const v = u((w & ~0x3ff) | rng('mut', w).bits(10));
  if (!src.has(v)) tag(v, 'mut');
  if (u(w & 0xfff80000) === 0xd5080000) return;   // dc/ic with Xt = xzr: the address 0 faults natively in every trial (no oracle data)
  for (const x of [u((w & ~0x1f) | 31), u((w & ~0x3e0) | (31 << 5))]) {   // Rt/Rd = zr and Rn = sp/zr: forms of their own, not left to the random draw above
    if (!src.has(x)) tag(x, 'mut');
  }
}
const firsthand = ['lib', 'remill', 'hand', 'spec'];
for (const w of [...src.keys()].filter((w) => firsthand.some((t) => src.get(w)!.has(t)))) add_variants(w);
// ---------- random sweep (decoder-filtered) ----------
const hexWords = (s: string): number[] => s.split(/\s+/).filter(Boolean).map((x) => parseInt(x, 16));
const sw = hexWords(sh(BIN, ['--sweep', String(SWEEP), String(SEED)]));
for (const w of sw) tag(w, 'sweep');
// corpus words through the same filter
const cand = [...src.keys()].filter((w) => !src.get(w)!.has('sweep'));
const filter = (ws: Iterable<number>): Set<number> => new Set(hexWords(sh(BIN, ['--filter'], [...ws].map((w) => hex8(w) + '\n').join(''))));
const acc = filter(cand);
err(`sweep ${SWEEP} -> ${sw.length} accepted words (${new Set(sw).size} distinct); lib+remill words ${cand.length} -> ${acc.size} accepted\n`);
// A leaf of the base whose encoding is sparse may get no word from any source above (8M random words give a leaf with 22 fixed bits two words on average, and none
// to one such leaf in seven). A leaf that no accepted word reaches gets the samples that the leaves of the optional features get, so that its forms exist.
const reached = new Set([...sw, ...acc]);
const popcount = (m: number): number => { let n = 0; for (; m; m = u(m & (m - 1))) n++; return n; };
const sparse = (ONLY.length ? SELECTED : LEAVES).filter((L) => !a64spec.optional_features(L, FEATURES).length && Math.min(...L.inc.map(([m]) => popcount(m))) >= 20);
const keys = new Map<number, Set<number>>();
for (const m of new Set(sparse.flatMap((L) => L.inc.map(([mm]) => mm)))) {
  const s = new Set<number>();
  for (const w of reached) s.add(u(w & m));
  keys.set(m, s);
}
const late = new Set<number>();
for (const L of sparse) {
  if (!L.inc.some(([m, v]) => keys.get(m)!.has(v))) for (const w of spec_samples(L)) if (!src.has(w)) late.add(w);
}
const before = new Set(src.keys());
const lateSorted = [...late].sort((a, b) => a - b);
for (const w of lateSorted) tag(w, 'spec');
for (const w of lateSorted) add_variants(w);
// These rare operand combinations were reached by seed 1 before the generator changed its random draws (corpus SHA-256
// a6584f6ee0c3bb1e39ea958456cf1974c7d68f0e62f70f7e59969fe05053c49e). Keep one encoding per form, with its assembly beside it.
// Add them after sampling the sparse leaves, so a fixed word cannot displace the samples of its leaf.
const baselineWords = fs.readFileSync(path.join(import.meta.dirname, 'baseline_words.tsv'), 'utf8').trimEnd().split('\n');
for (const line of baselineWords) tag(parseInt(line.split('\t')[0], 16), 'baseline');
const late_acc = filter([...src.keys()].filter((w) => !before.has(w)).sort((a, b) => a - b));
for (const w of late_acc) acc.add(w);
err(`sparse base leaves: ${sparse.length}, words added for sparse leaves and baseline forms: ${late_acc.size} accepted\n`);
const accepted = new Set([...new Set([...sw, ...acc])].filter((w) => selected(w) && !(u(w & 0xfff80000) === 0xd5080000 && (w & 31) === 31)));   // dc and ic with Xt = xzr: the address 0 faults natively in every trial (no oracle data)
const sortedNum = (s: Iterable<number>): number[] => [...s].sort((a, b) => a - b);
const txt = dis(sortedNum(accepted));
err(`accepted by decode(): ${accepted.size} distinct, llvm-mc valid: ${txt.size}\n`);
fs.writeFileSync(W + '/accepted_invalid.txt', sortedNum(accepted).filter((w) => !txt.has(w)).map((w) => hex8(w) + '\n').join(''));

const byform = new Map<string, number[]>();
const push = (m: Map<string, number[]>, k: string, w: number): void => {
  if (!m.has(k)) m.set(k, []);
  m.get(k)!.push(w);
};
// forms with fewer than K words: add register-field variants of their words (same signature, accepted by decode(), llvm-mc valid), so a form is not stuck with one rn==rm word
const comparable = (t: string): boolean => !CF.test(t) && !RESERVED.test(t) && !unpredictable(t) && !NONDET.test(t);
const few = new Map<string, number[]>();
for (const w of sortedNum(accepted)) {
  const t = txt.get(w);
  if (t !== undefined && comparable(t)) push(few, sig(t), w);
}
const extraSet = new Set<number>();
for (const ws0 of few.values()) {
  if (ws0.length < K) {
    for (const w of ws0) {
      const r_ = rng('var', w);
      for (let i = 0; i < 60; i++) {
        const a = r_.bits(5), b = r_.bits(5);
        extraSet.add(u((w & ~0x1f0000 & ~0x3e0) | (a << 16) | (b << 5)));
      }
    }
  }
}
const extra = [...extraSet].filter((w) => !accepted.has(w) && selected(w));
const ex_acc = hexWords(sh(BIN, ['--filter'], sortedNum(extra).map((w) => hex8(w) + '\n').join('')));
const ex_txt = dis(sortedNum(new Set(ex_acc)));
let nadd = 0;
for (const [w, t] of ex_txt) {
  if (!comparable(t)) continue;
  const f = sig(t);
  if (few.has(f) && few.get(f)!.length < K * 4) {
    few.get(f)!.push(w); txt.set(w, t); accepted.add(w); tag(w, 'formvar'); nadd++;
  }
}
err(`form variants added for sparse forms: ${nadd}\n`);
const cf_forms = new Map<string, number>(), nondet_forms = new Map<string, number>();
for (const w of sortedNum(accepted)) {
  const t = txt.get(w);
  if (t === undefined) continue;
  if (CF.test(t)) { count(cf_forms, sig(t)); continue; }
  if (RESERVED.test(t) || unpredictable(t)) continue;
  if (NONDET.test(t)) { count(nondet_forms, sig(t)); continue; }
  push(byform, sig(t), w);
}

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
  // SP is aligned on every trial. An unscaled acquire load or release store may fault on every picked offset if none is a multiple of the access width.
  // Keep those offsets and include one naturally aligned access of the same form. A nonzero offset keeps its immediate in the operand signature.
  if (/^(?:ldapur|stlur)\w* .*, \[sp, #i\]$/.test(f)) {
    const width = 1 << (pick[0] >>> 30);
    if (pick.every((w) => ((w >>> 12) & (width - 1)) !== 0)) {
      const w = u((pick[0] & ~(0x1ff << 12)) | (width << 12));
      const t = dis(filter([w])).get(w);
      if (t === undefined || sig(t) !== f || !selected(w)) fail(`gen: no aligned encoding for ${f}`);
      txt.set(w, t!); tag(w, 'aligned'); pick.push(w);
    }
  }
  pick.push(...ws.filter((w) => src.get(w)!.has('fix') && !pick.includes(w)));   // every width of a fixed-point conversion
  let target = f.includes('[') ? PER_FORM * 3 : PER_FORM;
  if (/^(?:f(?!mov)|[su]cvtf|[su]q|suqadd|usqadd)/.test(f)) target *= 4;     // floating-point arithmetic and saturating instructions: the boundaries of the FPSR flags (trial.h gen_fp_edge, gen_int_edge_regs) are a small part of the trials
  if (/\[x, (w|x, sxtx)/.test(f)) target *= 8;     // a 32-bit index (uxtw/sxtw) or a sign-extended 64-bit index (sxtx) makes most random states fault natively   # memory forms: only 20-50% of the trials survive the native-fault filter
  const reps = Math.max(1, Math.ceil(target / (pick.length * 20)));
  for (const w of pick) {
    const seq = branchseq(w), kind = seq === null ? 'single' : 'seq';
    for (let i = 0; i < (kind === 'single' ? reps : 1); i++) lines.push(`${kind}\t${f}\t${tags(w)}\t${txt.get(w)}\t${(seq ?? [w]).map(hex8).join(' ')}\t`);
  }
  forms_list.push([f, ws.length, pick.length]);
}
// fixed NaN vectors (trial.h kNanT): one line per FP form that reads an FP/vector register. Operand registers are rewritten to rd=0, rn=1, rm=2, ra=3 (the NaN patterns go into v1..v3);
// the rewritten word must disassemble to the same form with exactly those registers, else another word of the form is tried.
const VREG = /^(?:[bhsdq](\d+)|v(\d+)\.\w+(?:\[\d+\])?|v(\d+)\.\w+)$/;
function vregs(t: string): [number, number][] {
  const ops = partition(t, ' ')[1].split(',').map((o) => o.trim());
  const out: [number, number][] = [];
  ops.forEach((o, i) => {
    const m = VREG.exec(o);
    if (m) out.push([i, Number(m.slice(1).find((g) => g !== undefined))]);
  });
  return out;
}
const is_fp_mn = (t: string): boolean => {
  const mn = t.split(' ')[0];
  return mn.startsWith('f') || mn === 'scvtf' || mn === 'ucvtf';
};
// [new word, sources, whether it has a destination] or null
function nan_word(w: number, t: string): [number, number, boolean] | null {
  if (!is_fp_mn(t)) return null;
  const vr = vregs(t), mn = t.split(' ')[0];
  const nodest = ['fcmp', 'fcmpe', 'fccmp', 'fccmpe'].includes(mn);
  const has_dest = vr.length > 0 && vr[0][0] === 0 && !nodest;
  const nsrc = vr.length - (has_dest ? 1 : 0);
  if (nsrc < 1 || nsrc > 3) return null;
  let nw = has_dest ? u(w & ~0x1f) : w;
  nw = u((nw & ~(0x1f << 5)) | (1 << 5));
  if (nsrc >= 2) nw = u((nw & ~(0x1f << 16)) | (2 << 16));
  if (nsrc >= 3) nw = u((nw & ~(0x1f << 10)) | (3 << 10));
  return [nw, nsrc, has_dest];
}
const sameList = (a: number[], b: number[]): boolean => a.length === b.length && a.every((x, i) => x === b[i]);
const nan_lines: string[] = [], nan_ineligible: string[] = [];
for (const f of formNames) {
  if (!is_fp_mn(txt.get(byform.get(f)![0])!)) continue;
  let got: [number, number, string] | null = null;
  for (const w of byform.get(f)!) {
    const r = nan_word(w, txt.get(w)!);
    if (r === null) break;
    const [nw, nsrc, hd] = r;
    const t2 = dis([nw]).get(nw);
    if (t2 === undefined || sig(t2) !== f) continue;
    const regs = vregs(t2).map(([, n]) => n);
    if (!sameList(regs, [...(hd ? [0] : []), ...[1, 2, 3].slice(0, nsrc)]) && !sameList(regs, [1, 2].slice(0, nsrc))) continue;
    got = [nw, nsrc, t2];
    break;
  }
  if (got) nan_lines.push(`nan\t${f} [nan]\tnan\t${got[2]}\t${hex8(got[0])}\t${got[1].toString(16)}`);
  else nan_ineligible.push(f);
}
lines.push(...nan_lines);
// FPCR lines (kind fpcr, forms "... [fpcr]", trial.h kFpcr): the picked words of every floating-point form again, run under each FPCR value of the list instead of 0.
// FMOV, FABS and the like are among them: they must ignore the register.
const reads_fpcr = (t: string): boolean => is_fp_mn(t) || t.split(' ')[0].startsWith('bf');
const fpcr_lines = [...new Set(lines)].filter((l) => l.startsWith('single\t') && reads_fpcr(l.split('\t')[3])).map((l) => {
  const f = l.split('\t');
  return `fpcr\t${f[1]} [fpcr]\tfpcr\t${f[3]}\t${hex8(parseInt(f[4], 16))}\t`;
});
lines.push(...fpcr_lines);
err(`fpcr lines: ${fpcr_lines.length} (${new Set(fpcr_lines.map((l) => l.split('\t')[1])).size} forms)\n`);
err(`nan lines: ${nan_lines.length} forms (FP forms without a NaN source operand or not rewritable: ${nan_ineligible.length})\n`);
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
// what the corpus is a function of, for run.sh: a corpus borrowed from another host is accepted only with the seed and selectors of its own run, and unchanged
fs.writeFileSync(W + '/corpus.inputs', `seed\t${SEED}\nselectors\t${ONLY.join(' ')}\ncorpus_sha256\t${sha256(fs.readFileSync(W + '/corpus.tsv'))}\nspec_sha256\t${sha256(fs.readFileSync(SPEC))}\n`);
fs.writeFileSync(W + '/forms.tsv', 'signature\twords_accepted_valid\twords_picked\n' + forms_list.map(([f, n, k]) => `${f}\t${n}\t${k}\n`).join(''));
const sortedEntries = (m: Map<string, number>): [string, number][] => [...m].sort((a, b) => cmp(a[0], b[0]));
fs.writeFileSync(W + '/skipped_nondet.tsv', sortedEntries(nondet_forms).map(([f, n]) => `${f}\t${n}\n`).join('') + sortedEntries(seq_dropped).map(([f, n]) => `seq:${f}\t${n}\n`).join(''));
fs.writeFileSync(W + '/skipped_cf.tsv', sortedEntries(cf_forms).map(([f, n]) => `${f}\t${n}\n`).join(''));
fs.writeFileSync(W + '/remill_skipped.tsv', '# asm failures by isel\n' + sortedEntries(asm_fail).map(([k, v]) => `asm\t${k}\t${v}\n`).join('') + sortedEntries(skipped_text).map(([k, v]) => `skip\t${k}\t${v}\n`).join(''));
err(`forms ${forms_list.length}, corpus lines ${lines.length}\n`);
