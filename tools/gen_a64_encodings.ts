// gen_a64_encodings.ts INSTRUCTIONS.json OUT.rs [FEATURE...] : A64 encoding table from the Arm AARCHMRS open JSON (BSD-3-Clause, pinned in cmake/generated.cmake).
// One entry (mask, value) per cube of each A64 Instruction leaf (SVE and SME groups skipped): the leaf's own fixed bits AND every ancestor group's fixed bits AND its
// condition. IsFeatureImplemented(F) is true iff F is in the scope set: the feature table of the core (crates/core/src/features.rs), unless features are given here.
// A condition on fields (Rm != '11111', size != '00', ...) is expanded into cubes. A leaf whose cubes differ between the scope set and "every feature" also gets its
// all-feature cubes, flagged out of scope. should_be bits are fixed to their stated value. Aliases are not leaves (a word an alias matches is matched by its Instruction).
// The output is the class of a word only (allocated in scope, outside the scope, unallocated); the cubes are merged to fewer cubes with the same union.
// OUT is the Rust table of crates/core (ENCODINGS, START, MID; the lookup is in decode.rs), followed by FEATURE_ENCODINGS and FEATURE_ENCODINGS_START (the lookup is in features.rs): per optional
// feature of the scope, the words that are in scope with it and out of scope without it, as cubes (mask, value, feature). It is what an engine that leaves the
// feature out refuses. A word that needs two features is in the cubes of both.
// Run after the feature table changes: node tools/gen_a64_encodings.ts build/ext/aarchmrs-Instructions.json crates/core/src/generated/a64_encodings.rs
import fs from 'node:fs';
import path from 'node:path';
import * as a64spec from './a64spec.ts';
import type { Cube } from './a64spec.ts';

const REPO = path.join(import.meta.dirname, '..');
const [src, out, ...given] = process.argv.slice(2);
if (!src || !out) a64spec.fail('usage: node tools/gen_a64_encodings.ts INSTRUCTIONS.json OUT.rs [FEATURE...]');
const SCOPE = new Set(given.length ? given : a64spec.core_features(REPO));
const SKIP = process.env.ARMUSER_GEN_WITH_SVE_SME ? [] : ['sve', 'sme'];   // measurement only: the shipped table skips SVE and SME
const [meta, spec] = a64spec.load(src, SCOPE, SKIP);

const bit = (b: number): number => 2 ** b;
const key = (m: number, v: number): string => m + ',' + v;
const byNumber = (a: Cube, b: Cube): number => a[0] - b[0] || a[1] - b[1];
const sorted = (cubes: Iterable<Cube>): Cube[] => [...cubes].sort(byNumber);
const sameCubes = (p: Cube[], q: Cube[]): boolean => {   // equal as multisets: Python's sorted(p) == sorted(q)
  if (p.length !== q.length) return false;
  const a = sorted(p), b = sorted(q);
  return a.every((c, i) => c[0] === b[i][0] && c[1] === b[i][1]);
};
const uniq = (cubes: Iterable<Cube>): Map<string, Cube> => {
  const r = new Map<string, Cube>();
  for (const c of cubes) r.set(key(c[0], c[1]), c);
  return r;
};

// The same set of words with fewer cubes: drop repeats and cubes inside another cube, and join two cubes that differ in one fixed bit, until nothing changes.
function merge(cubes: Iterable<Cube>): Cube[] {
  let cur = uniq(cubes);
  for (;;) {
    const by = new Map<number, Set<number>>();
    for (const [m, v] of cur.values()) {
      if (!by.has(m)) by.set(m, new Set());
      by.get(m)!.add(v);
    }
    const joined = new Map<string, Cube>(), used = new Set<string>();
    for (const [m, vs] of by) {
      for (const v of vs) {
        for (let b = 0; b < 32; b++) {
          if ((m >>> b) & 1 && vs.has((v ^ bit(b)) >>> 0)) {
            used.add(key(m, v));
            const c: Cube = [(m & ~bit(b)) >>> 0, (v & ~bit(b)) >>> 0];
            joined.set(key(c[0], c[1]), c);
          }
        }
      }
    }
    const nxt = new Map<string, Cube>();
    for (const [k, c] of cur) if (!used.has(k)) nxt.set(k, c);
    for (const [k, c] of joined) nxt.set(k, c);
    const all = [...nxt.values()];
    const keep = new Map<string, Cube>();
    for (const [k, [m, v]] of nxt) {   // a cube is redundant when a more general one holds it
      if (!all.some(([m2, v2]) => m2 !== m && ((m2 & m) >>> 0) === m2 && ((v & m2) >>> 0) === v2)) keep.set(k, [m, v]);
    }
    if (keep.size === cur.size && [...keep.keys()].every((k) => cur.has(k))) return sorted(keep.values());
    cur = keep;
  }
}

// What the decoder needs from the table is only the class of a word: allocated in scope, outside the scope, or unallocated. Which leaf matched is not used.
// The in-scope cubes keep their union exactly. The out-of-scope cubes are used only after no in-scope cube matched, so a word inside an in-scope cube does not
// matter to them: they are cut by the in-scope union first (a cube inside one in-scope cube is dropped) and then merged like the others.
const insideRaw: Cube[] = [], outsideRaw: Cube[] = [];
const nleaf = spec.length;
let nraw = 0;
for (const L of spec) {
  insideRaw.push(...L.inc);
  const differ = !sameCubes(L.inc, L.allc);
  if (differ) outsideRaw.push(...L.allc);
  nraw += L.inc.length + (differ ? L.allc.length : 0);
}
const inside = merge(insideRaw);
const outside = merge(outsideRaw.filter(([m, v]) => !inside.some(([m2, v2]) => ((m & m2) >>> 0) === m2 && ((v & m2) >>> 0) === v2)));
const allfix = (0xf * bit(25)) >>> 0;
const bucketOf = (b: number, m: number, v: number): boolean => !(((b * bit(25)) ^ v) & m & allfix);
const bi: Cube[][] = Array.from({ length: 16 }, () => []), bo: Cube[][] = Array.from({ length: 16 }, () => []);
for (const [lst, bk] of [[inside, bi], [outside, bo]] as [Cube[], Cube[][]][]) {
  for (const [m, v] of lst) for (let b = 0; b < 16; b++) if (bucketOf(b, m, v)) bk[b].push([m, v]);
}

// The words that need a feature: per leaf, its words with the whole scope less its words with the feature taken out, and then less every word that is still in
// scope without the feature (another leaf may hold it). The subtraction of a cube is exact (a64spec.c_not).
function minus(cubes: Cube[], other: Cube[]): Cube[] {
  for (const [m2, v2] of other) {
    if (cubes.some(([m, v]) => !((v ^ v2) & m & m2))) cubes = a64spec.c_and(cubes, a64spec.c_not([[m2, v2]]));
  }
  return cubes;
}
const need: [number, number, string][] = [];   // [mask, value, feature]
const unmarked: string[] = [];   // the features whose words the JSON does not mark with a condition on the encoding: features.rs lists their words by hand (EXTRA)
for (const F of given.length ? [] : a64spec.core_features(REPO)) {
  if (a64spec.BASE.includes(F)) continue;
  const without = a64spec.load(src, new Set([...SCOPE].filter((f) => f !== F)), SKIP)[1];
  const still = merge(without.flatMap((L) => L.inc));
  let cubes: Cube[] = [];
  spec.forEach((L, i) => {
    const L2 = without[i];
    if (L.name !== L2.name) a64spec.fail('gen_a64_encodings: the leaves differ in order: ' + L.name + ' ' + L2.name);
    if (!sameCubes(L.inc, L2.inc)) cubes.push(...minus(L.inc, L2.inc));
  });
  cubes = merge(minus(cubes, still));
  if (!cubes.length) unmarked.push(F);
  for (const [m, v] of cubes) need.push([m, v, F]);
}
const nb: [number, number, string][][] = Array.from({ length: 16 }, () => []);
for (const [m, v, F] of need) for (let b = 0; b < 16; b++) if (bucketOf(b, m, v)) nb[b].push([m, v, F]);

// The licence block of the JSON (its copyright line and its statement of the licence) is carried whole into the header of the output; LICENSE holds the BSD-3-Clause text.
const lic = meta.license;
const scopeNames = [...SCOPE].sort(a64spec.byCodePoint);
const head = [`generated by gen_a64_encodings.ts from the Arm AARCHMRS open JSON (build ${meta.version.build}, ${meta.version.ref}); scope features: ${scopeNames.join(' ')}. Do not edit.`,
  lic.copyright, lic.info];
const rows: Cube[] = [], start: number[] = [], mid: number[] = [];   // per bucket (bits 28:25 of the word): the in-scope cubes, then the cubes of leaves outside the scope
for (let b = 0; b < 16; b++) {
  start.push(rows.length); rows.push(...bi[b]);
  mid.push(rows.length); rows.push(...bo[b]);
}
start.push(rows.length);
const n = rows.length;
const hex = (x: number): string => '0x' + x.toString(16).padStart(8, '0');
let text = '';
for (const line of head) text += `// ${line}\n`;
text += '// Per bucket (bits 28:25 of the word): the in-scope cubes (mask, value), then the cubes of leaves outside the scope.\n';
text += `pub static ENCODINGS: [(u32, u32); ${n}] = [\n`;
for (const [m, v] of rows) text += `    (${hex(m)}, ${hex(v)}),\n`;
text += `];\npub static START: [u32; 17] = [${start.join(', ')}];\npub static MID: [u32; 16] = [${mid.join(', ')}];\n`;
text += '// Per bucket: the cubes of the words that need an optional feature of the scope (mask, value, feature).\n';
text += `// No encoding condition of the JSON names: ${unmarked.join(' ') || 'none'}.\n`;
text += `use crate::features::Feat;\npub static FEATURE_ENCODINGS: [(u32, u32, Feat); ${nb.reduce((s, x) => s + x.length, 0)}] = [\n`;
for (let b = 0; b < 16; b++) for (const [m, v, F] of nb[b]) text += `    (${hex(m)}, ${hex(v)}, Feat::${F.slice('FEAT_'.length)}),\n`;
const ns = Array.from({ length: 17 }, (_, b) => nb.slice(0, b).reduce((s, x) => s + x.length, 0));
text += `];\npub static FEATURE_ENCODINGS_START: [u32; 17] = [${ns.join(', ')}];\n`;
fs.writeFileSync(out, text);
process.stderr.write(`leaves ${nleaf}, cubes ${nraw} -> in scope ${inside.length}, outside ${outside.length} (table entries ${n}, ${8 * n} bytes); scope [${scopeNames.map((s) => `'${s}'`).join(', ')}]\n`);
