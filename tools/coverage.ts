// coverage.ts : how much of the A64 instruction set in scope does the core's decoder accept, and how much of that has been compared with hardware.
//
// Usage: node tools/coverage.ts INSTRUCTIONS.json FEATURES.json --src REPO [--forms GATE_FORMS.tsv --corpus CORPUS.tsv] [--samples N] [--top N] [--cxx CXX] [--llvm-mc LLVM_MC] [--quiet] [--worklist]
//   INSTRUCTIONS.json, FEATURES.json  the Arm AARCHMRS files pinned in cmake/generated.cmake (ctest --test-dir build/native -L generated writes them to build/ext/).
//   --src REPO       repository root: the core (crates/core) is built with cargo and linked with CXX into a tiny reader that prints, for each hex word on stdin, "OK" or the reject reason.
//   --forms, --corpus  the difftest's per-form result table (status column first, form second) and its corpus (kind, form, source, text, hex word per line): a leaf counts as
//                    hardware-compared when one of its words is in the corpus under a form whose status is GREEN. Without them the column says "unknown".
//   --samples N      words generated per leaf (default 32); --top N: groups listed in the summary (default 15). Output is deterministic.
//   --llvm-mc PATH   the llvm-mc that tests/difftest/run.sh names by hash (default: ARMUSER_LLVM_MC). It sorts the rejected samples of the partly accepted leaves (see below); without it the column says "unknown".
//   --worklist       print only the leaves the decoder rejects in every sample, grouped into instruction classes, as JSON: [{class, features, leaves, file}].
// Exit status: 0 on success; non-zero when an input is missing or empty, the helper does not build, no leaf is in scope, or (with --llvm-mc) a partly accepted leaf has a rejected sample that is a valid form.
//
// Partly accepted leaves. The Arm JSON holds the encodings and their conditions (already applied to the samples) but no decode pseudocode, so it cannot say which words inside a leaf are
// reserved. The independent oracle is llvm-mc (+all features); it decides every rejected sample of such a leaf into one of
//   reserved   llvm-mc does not decode the word: the encoding is reserved, unallocated or UNDEFINED inside the leaf, so the rejection is correct;
//   feature    llvm-mc decodes the word, and the word also lies in a leaf of a feature outside the core's list: the rejection is correct;
//   el0        llvm-mc decodes the word, and it is not available at EL0: the leaf is HLT, DCPS or UDF, or a system form (MRS, MSR, SYS, SYSL) whose op1 (bits 18:16) is not 0b011;
//              the oracle cannot see privilege, the encoding's own op1 field says it;
//   MISSING    llvm-mc decodes the word and no such leaf holds it: a form the core lacks (a bug).
// A leaf is "MISSING" when one of its rejected samples is, else "feature", else "el0", else "reserved". The summary counts leaves and samples of each.
//
// Scope rule: a leaf is in scope when its condition (and every ancestor group's) holds with IsFeatureImplemented(F) true only for the features of the core's
// table (crates/core/src/features.rs under --src). Features.json gives, for the scope features and for the features left out, the architecture version that
// introduced each and the version from which it is mandatory. Leaves that are never reachable at EL0 (EL0_UNREACHABLE: ERET, DRPS, HVC, SMC) are out of scope too.
// A leaf belongs to the listed features its conditions name, FEAT_FP and FEAT_AdvSIMD aside; the per-feature table counts the leaves of each.
// The samples of a leaf are drawn with Draws (a64spec.ts) keyed by its name: the words the gate's coverage figures count.
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { parseArgs } from 'node:util';
import * as a64spec from './a64spec.ts';
import type { Cube, Leaf } from './a64spec.ts';
import { id, implications } from './features_ast.ts';
import type { Node } from './features_ast.ts';

const { fail, in_cubes, byCodePoint: cmp, Draws } = a64spec;
const EL0_UNREACHABLE = ['ERET', 'DRPS', 'HVC', 'SMC'];
const jsonList = (xs: string[]): string => JSON.stringify(xs);
const none = (x: string | null | undefined): string => x ?? 'none';
const hex8 = (w: number): string => w.toString(16).padStart(8, '0');
const cut = (s: string, n: number): string => [...s].slice(0, n).join('');
const lines = (text: string): string[] => {   // the lines of a text file, without an empty last line after the final newline
  const l = text.split('\n');
  if (l.length && l[l.length - 1] === '') l.pop();
  return l;
};

const HELPER = String.raw`
#include <stdio.h>
#include <stdint.h>
#include <stdlib.h>
#include "core/decode.h"
int main() {
  char line[64];
  while (fgets(line, sizeof line, stdin)) {
    armu::Insn in;
    const char *r = armu::decode(&in, (uint32_t) strtoul(line, nullptr, 16), 0x10000);
    puts(r ? r : "OK");
  }
  return 0;
}
`;

// Per feature: [introduced-in version, later-mandatory version or null] from the constraints of Features.json of the form F ==> v8ApN and vNApM [&& ...] ==> F.
function feature_table(file: string): Map<string, [string | null, string | null]> {
  const d = JSON.parse(fs.readFileSync(file, 'utf8'));
  const only = (n: Node): boolean => (id(n) !== null || (n._type === 'AST.BinaryOp' && (n.op === '&&' || n.op === '||') && only(n.left!) && only(n.right!)) || (n._type === 'AST.UnaryOp' && n.op === '!' && only(n.expr!)));
  const version = (s: string | null): boolean => /^v\w+$/.test(s ?? '');   // vNApM and the versions of the future architecture (vFATAp0)
  const first = (n: Node): Node => (n._type === 'AST.BinaryOp' ? n.left! : n);   // the first operand of the condition, which must be a version
  const tab = new Map<string, [string | null, string | null]>();
  for (const p of d.parameters) {
    const n: string = p.name;
    let intro: string | null = null, mand: string | null = null;
    for (const c of implications([p])) {
      const left = c.left!, right = c.right!;
      if (id(left) === n && version(id(right))) intro = id(right);
      if (id(right) === n && only(left) && version(id(first(left)))) mand = id(first(left));
    }
    tab.set(n, [intro, mand]);
  }
  return tab;
}

function build_helper(src: string, cxx: string): [string, string] {
  const work = fs.mkdtempSync(path.join(os.tmpdir(), 'armuser_cov_'));
  const cpp = path.join(work, 'h.cpp'), exe = path.join(work, 'h');
  fs.writeFileSync(cpp, HELPER);
  // the decoder is the Rust core: its static library and the C++ declaration of its entry point
  const cargo = ['rustc', '--release', '-j', '2', '-p', 'armuser-core', '--crate-type', 'staticlib', '--target-dir', path.join(work, 'cargo'), '--', '--cfg=armuser_freestanding', '--cfg=armuser_test_entries'];
  let r = spawnSync('cargo', cargo, { cwd: src, encoding: 'utf8', maxBuffer: 1 << 28 });
  if (r.status !== 0) fail('RED: the core library did not build\n' + (r.stderr ?? String(r.error)).slice(-2000));
  r = spawnSync(cxx, ['-std=c++20', '-O1', '-I', path.join(src, 'tests/include'), cpp, path.join(work, 'cargo/release/libarmuser_core.a'), '-o', exe], { encoding: 'utf8', maxBuffer: 1 << 28 });
  if (r.status !== 0) fail('RED: decoder helper did not build\n' + (r.stderr ?? String(r.error)).slice(-2000));
  return [exe, work];
}

function decode_words(exe: string, words: number[]): string[] {
  if (!words.length) return [];
  const r = spawnSync(exe, [], { input: words.map((w) => hex8(w) + '\n').join(''), encoding: 'utf8', maxBuffer: 1 << 28 });
  const out = r.stdout.split(/\r\n|\n|\r/);
  if (out.length && out[out.length - 1] === '') out.pop();
  if (r.status !== 0 || out.length !== words.length) fail(`RED: decoder helper failed (rc ${r.status}, ${out.length} lines for ${words.length} words)`);
  return out;
}

const MC_ARGS = ['--disassemble', '--triple=aarch64', '--mattr=+all'];

// The words llvm-mc decodes, as a set. One word per input line: llvm-mc warns by line number for a word it cannot decode (a warning of any kind counts as not decoded),
// and its output holds one encoding line for each of the others. A different count is an error, not a result.
function mc_valid(mc: string, given: number[]): Set<number> {
  const words = [...new Set(given)].sort((a, b) => a - b);
  if (!words.length) return new Set();
  const inp = words.map((w) => `0x${(w & 255).toString(16).padStart(2, '0')} 0x${((w >>> 8) & 255).toString(16).padStart(2, '0')} 0x${((w >>> 16) & 255).toString(16).padStart(2, '0')} 0x${(w >>> 24).toString(16).padStart(2, '0')}\n`).join('');
  const r = spawnSync(mc, [...MC_ARGS, '--show-encoding'], { input: inp, encoding: 'utf8', maxBuffer: 1 << 28 });
  const bad = new Set([...r.stderr.matchAll(/^<stdin>:(\d+):\d+: (?:warning|error):/gm)].map((m) => Number(m[1])));
  const ok = words.filter((_, i) => !bad.has(i + 1));
  const decoded = r.stdout.split(/\r\n|\n|\r/).filter((l) => l.includes('// encoding:')).length;
  if (r.status !== 0 || decoded !== ok.length || [...bad].some((i) => !(1 <= i && i <= words.length))) {
    fail(`RED: llvm-mc output does not match its input (rc ${r.status}, ${words.length} words, ${ok.length} without a diagnostic, ${decoded} decoded)`);
  }
  return new Set(ok);
}

// n deterministic words from the cubes: all-zero and all-one free bits, alternating bits, then pseudo-random fills, spread round-robin over the cubes.
function sample(name: string, all: Cube[], n: number): number[] {
  const rnd = new Draws(name);
  const cubes = all.slice(0, 64);
  const out: number[] = [], seen = new Set<number>();
  const fixed = [0x00000000, 0xffffffff, 0x55555555, 0xaaaaaaaa];
  let i = 0;
  while (out.length < n && i < n * 8) {
    const [m, v] = cubes[i % cubes.length];
    const q = Math.floor(i / cubes.length);
    const fill = q < fixed.length ? fixed[q] : rnd.bits(32);
    const w = (v | (fill & ~m)) >>> 0;
    i++;
    if (seen.has(w)) continue;
    seen.add(w);
    out.push(w);
  }
  return out;
}

// ---- the work list: the leaves that are not implemented, grouped into instruction classes (one file of crates/core/src/classes/ each) ----
// A leaf is not implemented when the decoder rejects every sample, or rejects some with one of the reasons below (a form the decoder names as missing; the other
// reasons of a partly accepted leaf are reserved encodings). Leaves that are UNDEFINED at EL0, and the system register leaves, whose samples fall outside the EL0
// table, are no work. A listed feature that has no leaf of its own is work until a class reports it (REPORTS in its file).
const EL0_UNDEFINED = ['HLT', 'DCPS1', 'DCPS2', 'DCPS3', 'UDF', 'SYS', 'SYSL', 'MSR', 'MRS'];
const SYSTEM_FORMS = ['SYS', 'SYSL', 'MSR', 'MRS'];   // op1 is bits 18:16; op1 == 0b011 is the EL0 space

// MSR (immediate) with op1 == 0b011: the PSTATE field is op2 (bits 7:5). SSBS, SVCR (SME) and TCO (MTE) belong to features outside the core's list; DAIFSet and DAIFClr trap at EL0
// (SCTLR_EL1.UMA clear is the Linux setting); the other op2 values name no field, and llvm-mc prints them as a generic system register write, which is no instruction.
const PSTATE_FEATURE_OP2 = [1, 3, 4];
const PSTATE_EL0_OP2 = [6, 7];

// 'feature', 'el0', 'reserved' for a rejected MSR (immediate) word of op1 == 0b011, or null when the leaf is not that one.
function pstate_cause(name: string, w: number): 'feature' | 'el0' | 'reserved' | null {
  if (name !== 'MSR_SI_pstate' || ((w >>> 16) & 7) !== 3) return null;
  const op2 = (w >>> 5) & 7;
  return PSTATE_FEATURE_OP2.includes(op2) ? 'feature' : PSTATE_EL0_OP2.includes(op2) ? 'el0' : 'reserved';
}

// Whether a rejection of word w in leaf `name` is correct because the form is not available at EL0. The system forms carry their privilege in the word (op1 != 0b011),
// so an EL0 encoding in such a leaf is never excused by the leaf's name.
function el0_rejection(name: string, w: number): boolean {
  const base = name.split('_')[0];
  if (SYSTEM_FORMS.includes(base)) return ((w >>> 16) & 7) !== 3;
  return EL0_UNDEFINED.includes(base);
}
const MISSING_FORM = ['FCVTN2', 'FCVTN single->half / reserved', 'FCVTL2', 'FCVTL half->single / reserved',
  'vector two-reg misc (variant)', 'scalar two-reg misc (variant)'];
const NO_LEAF: [string, string[]][] = [['FEAT_DIT', ['MSR_SI_pstate', 'MRS_RS_systemmove', 'MSR_SR_systemmove']],   // msr DIT, #imm and mrs/msr of the DIT register
  ['FEAT_PMULL', ['PMULL_asimddiff_L']]];                                                                            // pmull of 64-bit elements
const SCALAR_FP = ['floatdp1', 'floatdp2', 'floatdp3', 'floatcmp', 'floatccmp', 'floatimm', 'floatsel'];
type Rule = (f: Set<string>, parent: string, m: string) => boolean;
const has = (...features: string[]): Rule => (f) => features.some((x) => f.has(x));
const starts = (m: string, ...p: string[]): boolean => p.some((x) => m.startsWith(x));
// [class, module, rule on (the leaf's features of the list, its innermost group, its mnemonic)]; the first rule that holds takes the leaf.
const CLASSES: [string, string, Rule][] = [
  ['AES and PMULL', 'aes_pmull', has('FEAT_AES', 'FEAT_PMULL')],
  ['SHA1 and SHA256', 'sha1_sha256', has('FEAT_SHA1', 'FEAT_SHA256')],
  ['SHA512 and SHA3', 'sha512_sha3', has('FEAT_SHA512', 'FEAT_SHA3')],
  ['CRC32, flag manipulation, DIT and SB', 'int_misc', has('FEAT_CRC32', 'FEAT_FlagM', 'FEAT_FlagM2', 'FEAT_DIT', 'FEAT_SB')],
  ['DC CVAP and CVADP, WFET and WFIT', 'cache_wait', has('FEAT_WFxT', 'FEAT_DPB', 'FEAT_DPB2')],
  ['LDLAR and STLLR, DSB nXS, CLRBHB', 'lor_xs_clrbhb', has('FEAT_LOR', 'FEAT_XS', 'FEAT_CLRBHB')],
  ['RCPC loads and stores', 'rcpc', has('FEAT_LRCPC', 'FEAT_LRCPC2')],
  ['BF16 and complex-number arithmetic', 'bf16_fcma', has('FEAT_BF16', 'FEAT_FCMA')],
  ['rounding doubling multiply-accumulate, dot products and scalar SQDMULL', 'sat_dot', (f, parent, m) => has('FEAT_RDM', 'FEAT_DotProd', 'FEAT_I8MM')(f, parent, m) || ['SQDMLAL', 'SQDMLSL', 'SQDMULL'].includes(m)],
  ['half precision: scalar arithmetic, compares and FCVT', 'half_scalar', (f, parent, m) => (f.has('FEAT_FP16') && SCALAR_FP.includes(parent)) || (m === 'FCVT' && parent === 'floatdp1')],
  ['half precision: scalar conversions to and from integers', 'half_convert', (f, parent) => f.has('FEAT_FP16') && ['float2int', 'float2fix'].includes(parent)],
  ['half precision: vector two-register instructions', 'half_vec_misc', (f, parent) => f.has('FEAT_FP16') && ['asimdmiscfp16', 'asisdmiscfp16'].includes(parent)],
  ['half precision: vector arithmetic, pairwise, across lanes, by element, FMLAL', 'half_vec_arith', has('FEAT_FP16', 'FEAT_FHM')],
  ['FRINT family', 'frint', (f, parent, m) => f.has('FEAT_FRINTTS') || m.startsWith('FRINT')],
  ['FP rounding conversions to integers', 'fp_round_convert', (f, parent) => f.has('FEAT_JSCVT') || parent === 'float2int'],
  ['FP maximum and minimum', 'fp_minmax', (f, parent, m) => starts(m, 'FMAX', 'FMIN')],
  ['vector FP compare and bitwise select', 'vec_fp_compare', (f, parent, m) => starts(m, 'FCM', 'FAC') || ['BIF', 'BSL'].includes(m)],
  ['vector FP conversions', 'vec_fp_convert', (f, parent, m) => m.startsWith('FCVT') || ['SCVTF', 'UCVTF'].includes(m)],
  ['vector FP unary and reciprocal estimates', 'vec_fp_unary', (f, parent, m) => ['FABS', 'FNEG', 'FSQRT', 'FRECPE', 'FRSQRTE', 'URECPE', 'URSQRTE', 'FRECPX'].includes(m)],
  ['vector FP arithmetic', 'vec_fp_arith', (f, parent, m) => ['FABD', 'FADDP', 'FDIV', 'FMLA', 'FMLS', 'FMULX', 'FNMUL', 'FRECPS', 'FRSQRTS'].includes(m)],
];

// Feature names that a class file names in REPORTS.
function reported_features(src: string): Set<string> {
  const out = new Set<string>(), d = path.join(src, 'crates/core/src/classes');
  for (const fn of fs.readdirSync(d).sort(cmp)) {
    if (!fn.endsWith('.rs')) continue;
    const m = /pub const REPORTS: &\[Feat\] = &\[([^]*?)\];/.exec(fs.readFileSync(path.join(d, fn), 'utf8'));
    if (m) for (const x of m[1].matchAll(/Feat::(\w+)/g)) out.add('FEAT_' + x[1]);
  }
  return out;
}

type Result = [Leaf, string, string[], string];   // leaf, status, reject names, compared
type WorkRow = { class: string; features: string[]; leaves: string[]; file: string };
function worklist(res: Result[], scope: string[], src: string): WorkRow[] {
  const reported = reported_features(src);
  const byname = new Map(res.map((r) => [r[0].name, r[0]]));
  const work = res.filter(([L, st, rej]) => (st === 'none' && !EL0_UNDEFINED.includes(L.name.split('_')[0])) || (st === 'some' && rej.some((x) => MISSING_FORM.includes(x)))).map((r) => r[0]);
  const extra = new Map<string, string>();   // leaf name -> the feature without a leaf it stands for
  for (const [f, names] of NO_LEAF) {
    if (scope.includes(f) && !reported.has(f)) {
      for (const n of names) {
        if (!byname.has(n)) fail(`RED: no leaf ${n} for ${f}`);
        extra.set(n, f);
      }
    }
  }
  const out = new Map(CLASSES.map((c) => [c[0], { class: c[0], features: new Set<string>(), leaves: [] as string[], file: `crates/core/src/classes/${c[1]}.rs` }]));
  for (const L of [...work, ...[...extra.keys()].map((n) => byname.get(n)!)]) {
    const f = new Set(a64spec.optional_features(L, scope));
    if (extra.has(L.name)) f.add(extra.get(L.name)!);
    const hit = CLASSES.filter((c) => c[2](f, L.parent, L.name.split('_')[0]));
    if (!hit.length) fail(`RED: leaf ${L.name} (${L.parent}, features ${jsonList([...f].sort(cmp))}) fits no class of the work list`);
    const e = out.get(hit[0][0])!;
    e.leaves.push(L.name);
    for (const x of f.size ? f : [...L.feats].filter((x) => a64spec.BASE.includes(x))) e.features.add(x);
  }
  const rows = [...out.values()].filter((e) => e.leaves.length).map((e) => ({ class: e.class, features: [...e.features].sort(cmp), leaves: [...e.leaves].sort(cmp), file: e.file }));
  if (!rows.length) fail('RED: the work list is empty');
  return rows;
}

// The listed features a leaf belongs to, joined by '+'; the base otherwise.
function feature_of(L: Leaf, scope: string[]): string {
  return a64spec.optional_features(L, scope).join('+') || ([...L.feats].some((f) => a64spec.BASE.includes(f)) ? 'FEAT_FP/FEAT_AdvSIMD' : 'A64 base');
}

// One JSON object per line of the work list.
const jsonRow = (r: WorkRow): string => JSON.stringify(r);

type Args = { instructions: string; features: string; src: string; forms: string | null; corpus: string | null; samples: number; top: number; llvm_mc: string | null; cxx: string; quiet: boolean; worklist: boolean };
function parse(argv: string[]): Args {
  const usage = 'usage: coverage.ts INSTRUCTIONS.json FEATURES.json --src REPO [--forms FORMS] [--corpus CORPUS] [--samples N] [--top N] [--llvm-mc LLVM_MC] [--cxx CXX] [--quiet] [--worklist]';
  const bad = (m: string): never => {
    process.stderr.write(`${usage}\ncoverage.ts: error: ${m}\n`);
    process.exit(2);
  };
  let parsed;
  try {
    parsed = parseArgs({
      args: argv,
      allowPositionals: true,
      options: {
        src: { type: 'string' }, forms: { type: 'string' }, corpus: { type: 'string' }, samples: { type: 'string', default: '32' }, top: { type: 'string', default: '15' },
        'llvm-mc': { type: 'string', default: process.env.ARMUSER_LLVM_MC }, cxx: { type: 'string', default: process.env.CXX ?? 'c++' },
        quiet: { type: 'boolean', default: false }, worklist: { type: 'boolean', default: false }, help: { type: 'boolean', short: 'h', default: false },
      },
    });
  } catch (e) {
    return bad((e as Error).message);
  }
  const { values: v, positionals: pos } = parsed;
  if (v.help) {
    process.stdout.write(usage + '\n');
    process.exit(0);
  }
  if (pos.length !== 2) bad('expected INSTRUCTIONS.json and FEATURES.json');
  if (v.src === undefined) bad('--src is required');
  for (const name of ['samples', 'top'] as const) if (!/^\d+$/.test(v[name]!)) bad(`--${name}: not a number: '${v[name]}'`);
  return {
    instructions: pos[0], features: pos[1], src: v.src!, forms: v.forms ?? null, corpus: v.corpus ?? null, samples: Number(v.samples), top: Number(v.top),
    llvm_mc: v['llvm-mc'] ?? null, cxx: v.cxx!, quiet: v.quiet!, worklist: v.worklist!,
  };
}

function main(): void {
  const a = parse(process.argv.slice(2));
  for (const p of [a.instructions, a.features]) {
    if (!fs.existsSync(p) || !fs.statSync(p).isFile() || fs.statSync(p).size === 0) fail('RED: missing or empty input ' + p);
  }
  if (Boolean(a.forms) !== Boolean(a.corpus)) fail('RED: --forms and --corpus go together');

  let text = '';
  const print = (...xs: (string | number)[]): void => { text += xs.join(' ') + '\n'; };
  const ftab = feature_table(a.features);
  const scope = a64spec.core_features(a.src);
  const say = a.worklist ? (..._: string[]): void => {} : print;
  say(`# scope rule: in scope = leaf whose condition and ancestors hold with IsFeatureImplemented(F) true only for the features of crates/core/src/features.rs; minus EL0-unreachable leaves ${jsonList(EL0_UNREACHABLE)}`);
  for (const f of scope) {
    if (!ftab.has(f)) fail(`RED: ${f} of the core feature table is not a feature of ${a.features}`);
    say(`# scope feature ${f}: introduced ${none(ftab.get(f)![0])}, mandatory from ${none(ftab.get(f)![1])}`);
  }
  const leaves = a64spec.load(a.instructions, new Set(scope))[1];
  const el0 = (L: Leaf): boolean => EL0_UNREACHABLE.includes(L.name.split('_')[0]);
  const inscope = leaves.filter((L) => L.inc.length && !el0(L));
  const outscope = leaves.filter((L) => !L.inc.length || el0(L));
  const outfeat = new Map<string, number>();
  for (const L of outscope) for (const f of L.feats) if (!scope.includes(f)) outfeat.set(f, (outfeat.get(f) ?? 0) + 1);
  say(`# leaves in the JSON: ${leaves.length}, in scope: ${inscope.length}, out of scope: ${outscope.length} (${leaves.filter((L) => L.inc.length && el0(L)).length} of them by EL0 reachability)`);
  say('# features out of scope (leaves conditioned on them; introduced in; mandatory from): ' + [...outfeat].sort((x, y) => cmp(x[0], y[0])).map(([f, n]) => {
    const [intro, mand] = ftab.get(f) ?? ['?', null];
    return `${f}(${n};${none(intro)};${none(mand)})`;
  }).join(', '));
  if (!inscope.length) fail('RED: no leaf in scope');

  // hardware-compared words
  let hw: Set<number> | null = null;
  if (a.forms && a.corpus) {
    const green = new Set<string>();
    lines(fs.readFileSync(a.forms, 'utf8')).forEach((l, i) => {
      const f = l.split('\t');
      if (i === 0 || f.length < 2) return;
      if (f[0] === 'GREEN') green.add(f[1]);
    });
    if (!green.size) fail('RED: no GREEN form in ' + a.forms);
    hw = new Set();
    let rows = 0;
    for (const l of lines(fs.readFileSync(a.corpus, 'utf8'))) {
      const f = l.split('\t');
      rows++;
      if (f.length >= 5 && green.has(f[1])) {
        const ws = f[4].trim().split(/\s+/).filter(Boolean);
        if (ws.some((x) => !/^[+-]?(0[xX])?[0-9a-fA-F]+$/.test(x))) fail('RED: unparsable word column in the corpus row: ' + cut(l, 120));
        for (const x of ws) hw.add(parseInt(x, 16) >>> 0);
      }
    }
    if (!hw.size) fail(`RED: no corpus word under a GREEN form (${rows} rows)`);
    say(`# hardware-compared words: ${hw.size} (GREEN forms ${green.size}, corpus rows ${rows})`);
  }

  const mc = a.llvm_mc || null;
  if (mc) {
    try { fs.accessSync(mc, fs.constants.X_OK); } catch { fail('RED: llvm-mc is not executable: ' + mc); }
  }
  const hwList = hw === null ? null : [...hw];
  const [exe, work] = build_helper(a.src, a.cxx);
  const res: Result[] = [];
  const rejected = new Map<string, [number, string][]>();   // name of a partly accepted leaf -> its rejected samples (word, reason)
  const cause = new Map<string, [number, number, number, string[], number]>();   // leaf name -> reserved, feature, missing samples, missing examples, el0
  const oos_acc: [Leaf, number, number, number][] = [];
  let oos_words = 0;
  try {
    // in-scope leaves
    for (const L of inscope) {
      const ws = sample(L.name, L.inc, a.samples);
      const out = decode_words(exe, ws);
      const ok = out.filter((o) => o === 'OK').length;
      const st = ok === ws.length ? 'all' : ok === 0 ? 'none' : 'some';
      const rej = [...new Set(out.filter((o) => o !== 'OK'))].sort(cmp);
      const compared = hwList === null ? 'unknown' : hwList.some((w) => in_cubes(w, L.inc)) ? 'yes' : 'no';
      res.push([L, st, rej, compared]);
      if (st === 'some') rejected.set(L.name, ws.map((w, i) => [w, out[i]] as [number, string]).filter(([, o]) => o !== 'OK'));
      if (!mc && !a.quiet && !a.worklist) print([L.name, L.parent, feature_of(L, scope), st, cut(rej.join(' | '), 200) || '-', compared].join('\t'));
    }
    // the rejected samples of the partly accepted leaves
    if (mc) {
      const valid = mc_valid(mc, [...rejected.values()].flatMap((rs) => rs.map(([w]) => w)));
      const offeat = outscope.filter((L) => !el0(L)).flatMap((L) => L.allc);
      for (const [name, rs] of rejected) {
        const k: [number, number, number, string[], number] = [0, 0, 0, [], 0];
        for (const [w, o] of rs) {
          const pc = pstate_cause(name, w);
          if (!valid.has(w)) k[0]++;
          else if (pc) k[({ reserved: 0, feature: 1, el0: 4 } as const)[pc]]++;
          else if (el0_rejection(name, w)) k[4]++;
          else if (in_cubes(w, offeat)) k[1]++;
          else { k[2]++; k[3].push(`${hex8(w)} ${o}`); }
        }
        cause.set(name, k);
      }
      if (!a.quiet && !a.worklist) {
        for (const [L, st, rej, compared] of res) {
          const k = cause.get(L.name);
          const verdict = k === undefined ? '-' : k[2] ? 'MISSING' : k[1] ? 'feature' : k[4] ? 'el0' : 'reserved';
          print([L.name, L.parent, feature_of(L, scope), st, cut(rej.join(' | '), 200) || '-', compared, verdict].join('\t'));
        }
      }
    }
    // out-of-scope leaves: accepted words that match no in-scope cube
    const allin = inscope.flatMap((L) => L.inc);
    for (const L of outscope) {
      const cubes = !el0(L) || !L.inc.length ? L.allc : L.inc;
      if (!cubes.length) continue;
      const ws = sample(L.name, cubes, a.samples).filter((w) => !in_cubes(w, allin));
      oos_words += ws.length;
      const out = decode_words(exe, ws);
      const acc = ws.filter((_, i) => out[i] === 'OK');
      if (acc.length) oos_acc.push([L, acc.length, ws.length, acc[0]]);
    }
  } finally {
    fs.rmSync(work, { recursive: true, force: true });
  }

  if (a.worklist) {
    process.stdout.write('[\n' + worklist(res, scope, a.src).map(jsonRow).join(',\n') + '\n]\n');   // one class per line
    return;
  }
  const n = res.length, full = res.filter((r) => r[1] === 'all').length, part = res.filter((r) => r[1] === 'some').length, nnone = res.filter((r) => r[1] === 'none').length;
  const accepted = res.filter((r) => r[1] !== 'none');
  print(`\n# summary (${a.samples} words per leaf, deterministic)`);
  print(`in-scope leaves\t${n}`);
  print(`decoder accepts all samples\t${full}`);
  print(`decoder accepts some samples\t${part}`);
  print(`decoder rejects all samples\t${nnone}`);
  if (mc) {
    const ks = [...cause.values()];
    const nmi = ks.filter((k) => k[2]).length, nfe = ks.filter((k) => !k[2] && k[1]).length, nel = ks.filter((k) => !k[2] && !k[1] && k[4]).length;
    const nres = cause.size - nmi - nfe - nel;
    print(`partly accepted leaves: only reserved samples rejected\t${nres}`);
    print(`partly accepted leaves: a rejected sample of a feature outside the list (none MISSING)\t${nfe}`);
    print(`partly accepted leaves: a rejected sample unavailable at EL0 (none MISSING, none of a feature)\t${nel}`);
    print(`partly accepted leaves: a rejected sample that is a valid form (MISSING)\t${nmi}`);
    print('rejected samples of partly accepted leaves: reserved, feature outside the list, EL0_UNDEFINED, MISSING\t' + ([0, 1, 4, 2] as const).map((i) => ks.reduce((s, k) => s + (k[i] as number), 0)).join('\t'));
    for (const [name, k] of [...cause].sort((x, y) => cmp(x[0], y[0]))) {
      if (k[2]) print(`MISSING\t${name}\t${k[2]} of ${k[0] + k[1] + k[2] + k[4]} rejected samples\te.g. ${k[3][0]}`);
    }
  } else {
    print('partly accepted leaves by cause\tunknown (no --llvm-mc)');
  }
  if (hw !== null) {
    print(`accepted (all or some) and never hardware-compared\t${accepted.filter((r) => r[3] === 'no').length}`);
    print(`accepted (all) and never hardware-compared\t${res.filter((r) => r[1] === 'all' && r[3] === 'no').length}`);
    print(`hardware-compared leaves\t${res.filter((r) => r[3] === 'yes').length}`);
    print(`hardware-compared but decoder rejects all samples\t${res.filter((r) => r[3] === 'yes' && r[1] === 'none').length}`);
  } else {
    print('accepted and never hardware-compared\tunknown (no --forms/--corpus)');
  }
  const byf = new Map<string, Map<string, number>>();
  const bump = (c: Map<string, number>, k: string, d: number): void => { c.set(k, (c.get(k) ?? 0) + d); };
  for (const [L, st, , compared] of res) {
    const f = feature_of(L, scope);
    if (!byf.has(f)) byf.set(f, new Map());
    const c = byf.get(f)!;
    bump(c, 'leaves', 1); bump(c, st, 1); bump(c, 'hw', compared === 'yes' ? 1 : 0);
  }
  print(`\n# per feature: leaves, decoder accepts all samples, some, none, hardware-compared leaves${hw !== null ? '' : ' (unknown: no --forms/--corpus)'}`);
  for (const f of ['A64 base', 'FEAT_FP/FEAT_AdvSIMD', ...scope.filter((x) => !a64spec.BASE.includes(x)), ...[...byf.keys()].filter((k) => k.includes('+')).sort(cmp)]) {
    const c = byf.get(f) ?? new Map<string, number>();
    const g = (k: string): number => c.get(k) ?? 0;
    print([f, g('leaves'), g('all'), g('some'), g('none'), hw !== null ? g('hw') : '-'].join('\t'));
  }
  const byc = new Map<string, [number, number, number]>();
  for (const [L, st] of res) {
    const k = `${L.group}/${L.parent}`;
    if (!byc.has(k)) byc.set(k, [0, 0, 0]);
    const v = byc.get(k)!;
    v[0]++; v[1] += st === 'none' ? 1 : 0; v[2] += st === 'some' ? 1 : 0;
  }
  print('\n# largest groups of rejected leaves (group/class: rejected leaves, partly accepted, leaves in class)');
  for (const [k, v] of [...byc].sort((x, y) => y[1][1] - x[1][1] || cmp(x[0], y[0])).slice(0, a.top)) print(`${k}\t${v[1]}\t${v[2]}\t${v[0]}`);
  print(`\n# out-of-scope leaves sampled: ${outscope.length}, sampled words outside every in-scope leaf: ${oos_words}, leaves with an accepted word: ${oos_acc.length}`);
  for (const [L, k, t, w] of [...oos_acc].sort((x, y) => cmp(x[0].name, y[0].name))) print(`oos-accepted\t${L.name}\t${L.parent}\t${k}/${t}\t${hex8(w)}`);
  process.stdout.write(text);
  if ([...cause.values()].some((k) => k[2])) {
    process.stderr.write('RED: partly accepted leaves reject valid forms (MISSING lines above)\n');
    process.exitCode = 1;
  }
}

main();
