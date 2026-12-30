// a64spec.ts : the instruction leaves of the Arm AARCHMRS open JSON (BSD-3-Clause, pinned in cmake/generated.cmake) as bit cubes, and the feature list of the core.
// A cube is [mask, value] over the 32 bits of a word, both unsigned; a set of words is a list of cubes.
import fs from 'node:fs';
import { execFileSync } from 'node:child_process';

export type Cube = [number, number];
export type Leaf = { name: string; group: string; parent: string; inc: Cube[]; allc: Cube[]; feats: Set<string>; fields: Map<string, Range> };

export function fail(message: string): never {
  process.stderr.write(message + '\n');
  process.exit(1);
}

const bit = (b: number): number => 2 ** b;   // 1 << 31 is negative in JavaScript
const ALL: Cube[] = [[0, 0]];
const NONE: Cube[] = [];
export function c_and(p: Cube[], q: Cube[]): Cube[] {
  const r: Cube[] = [];
  for (const [m1, v1] of p) {
    for (const [m2, v2] of q) {
      if ((v1 ^ v2) & m1 & m2) continue;
      r.push([(m1 | m2) >>> 0, (v1 | v2) >>> 0]);
    }
  }
  return r;
}
export function c_not(p: Cube[]): Cube[] {
  let res = ALL;
  for (const [m, v] of p) {   // not(cube) = disjoint cubes, one per fixed bit
    const neg: Cube[] = [];
    let pm = 0, pv = 0;
    for (let b = 0; b < 32; b++) {
      if ((m >>> b) & 1) {
        neg.push([(pm | bit(b)) >>> 0, (pv | ((((v >>> b) & 1) ^ 1) * bit(b))) >>> 0]);
        pm = (pm | bit(b)) >>> 0;
        pv = (pv | (v & bit(b))) >>> 0;
      }
    }
    res = c_and(res, neg);
  }
  return res;
}

type Range = [number, number];
const rng = (e: any): Range => [e.range.start, e.range.width];
const unquote = (s: string): string => s.replace(/^'+|'+$/g, '');
function check(ok: boolean, what: string): void {
  if (!ok) fail('a64spec: unexpected JSON: ' + what);
}
function enc_cube(vals: any[]): Cube[] {
  let m = 0, v = 0;
  for (const e of vals) {
    const [s, w] = rng(e);
    const bits = unquote(e.value.value), sb = unquote(e.should_be_mask.value);
    check(bits.length === w && w === sb.length, JSON.stringify(e).slice(0, 300));
    for (let i = 0; i < bits.length; i++) {
      const ch = bits[i];
      if (ch === 'x') continue;   // a should-be bit ((0)/(1) in the ARM ARM: UNPREDICTABLE or ignored when wrong) is fixed like a required bit: the gate corpus and real code all use the stated value
      const b = s + w - 1 - i;
      m = (m | bit(b)) >>> 0;
      v = (v | (Number(ch) * bit(b))) >>> 0;
    }
  }
  return [[m, v]];
}
function pat(fields: Map<string, Range>, name: string, lit: string): Cube[] {   // field == bit pattern with x
  const [s, w] = fields.get(name)!;
  const bits = unquote(lit);
  check(bits.length === w, name + ' ' + lit);
  let m = 0, v = 0;
  for (let i = 0; i < bits.length; i++) {
    const ch = bits[i];
    if (ch !== 'x') {
      const b = s + w - 1 - i;
      m = (m | bit(b)) >>> 0;
      v = (v | (Number(ch) * bit(b))) >>> 0;
    }
  }
  return [[m, v]];
}

// The words a condition holds for. IsFeatureImplemented(F) is true iff F is in feats (null: every feature); each F met is added to used.
function cond(c: any, fields: Map<string, Range>, feats: Set<string> | null, used: Set<string>): Cube[] {
  const t = c._type;
  if (t === 'AST.Bool') return c.value ? ALL : NONE;
  if (t === 'AST.Function' && c.name === 'IsFeatureImplemented') {
    const f = c.arguments[0].value;
    used.add(f);
    return feats === null || feats.has(f) ? ALL : NONE;
  }
  if (t === 'AST.UnaryOp' && c.op === '!') return c_not(cond(c.expr, fields, feats, used));
  if (t === 'AST.BinaryOp') {
    const op = c.op;
    if (op === '&&') return c_and(cond(c.left, fields, feats, used), cond(c.right, fields, feats, used));
    if (op === '||') return [...cond(c.left, fields, feats, used), ...cond(c.right, fields, feats, used)];
    if (op === 'IN' && c.left._type === 'AST.Identifier' && c.right._type === 'AST.Set') {
      const r: Cube[] = [];
      for (const x of c.right.values) r.push(...pat(fields, c.left.value, x.value));
      return r;
    }
    if (op === '==' && c.left._type === 'AST.SquareOp' && c.right._type === 'Values.Value') {
      const name = c.left.var.value, [slice] = c.left.arguments;
      const [, width] = fields.get(name)!;
      const high = slice.left.value, low = slice.right.value;
      const bits = unquote(c.right.value);
      check(slice._type === 'AST.Slice' && bits.length === high - low + 1 && high < width && low >= 0, name);
      return pat(fields, name, 'x'.repeat(width - high - 1) + bits + 'x'.repeat(low));
    }
    if ((op === '==' || op === '!=') && c.left._type === 'AST.Identifier' && c.right._type === 'Values.Value') {
      const cube = pat(fields, c.left.value, c.right.value);
      return op === '==' ? cube : c_not(cube);
    }
  }
  fail('unhandled condition: ' + JSON.stringify(c).slice(0, 300));
}

// A JSON value as a condition: absent, null, false, 0, '' and an empty array or object count as none.
function present(x: any): boolean {
  if (x === undefined || x === null) return false;
  if (typeof x === 'object') return Object.keys(x).length > 0;
  return Boolean(x);
}

const parsed = new Map<string, any>();
// [meta, leaves] of the selected instruction set. A leaf: name, group (top-level group), parent (innermost group), inc (its words when only the scope features
// are implemented), allc (its words when every feature is), feats (every feature its condition or an ancestor's names). Aliases are not leaves. skip: top-level groups left out.
// The JSON is parsed once per file: a generator loads the leaves once for each feature of the scope.
export function load(file: string, scope: Set<string> | null, skip: string[] = [], isa: 'A64' | 'A32' | 'T32' = 'A64'): [any, Leaf[]] {
  if (!parsed.has(file)) parsed.set(file, JSON.parse(fs.readFileSync(file, 'utf8')));
  const d = parsed.get(file);
  const sets = d.instructions.filter((x: any) => x.name === isa);
  if (sets.length !== 1) fail(`RED: no ${isa} instruction set in ${file}`);
  const leaves: Leaf[] = [];
  function walk(n: any, inc: Cube[], allc: Cube[], outer: Map<string, Range>, at: string[], feats: Set<string>): void {
    const ev: any[] = (present(n.encoding) && n.encoding.values) || [];
    const fields = new Map(outer);
    for (const e of ev) if (e._type.endsWith('Field')) fields.set(e.name, rng(e));
    const ec = enc_cube(ev);
    const c = n.condition;
    const used = new Set<string>();
    if (present(c)) {
      inc = c_and(c_and(inc, ec), cond(c, fields, scope, used));
      allc = c_and(c_and(allc, ec), cond(c, fields, null, used));
    } else {
      inc = c_and(inc, ec);
      allc = c_and(allc, ec);
    }
    feats = new Set([...feats, ...used]);
    const t = n._type;
    if (t === 'Instruction.Instruction') {
      const variable = new Map<string, Range>();
      for (const e of ev) {
        if (!e._type.endsWith('Field')) continue;
        const [start, width] = rng(e);
        const mask = (2 ** width - 1) << start;
        if (inc.some(([m, v]) => (~m | (v ^ inc[0][1])) & mask)) variable.set(e.name, [start, width]);
      }
      leaves.push({ name: n.name, group: at.length ? at[0] : '', parent: at.length ? at[at.length - 1] : '', inc, allc, feats, fields: variable });
      return;
    }
    if (t === 'Instruction.InstructionAlias') return;
    for (const ch of n.children ?? []) walk(ch, inc, allc, fields, [...at, n.name], feats);
  }
  for (const g of sets[0].children) {
    if (skip.includes(g.name)) continue;
    walk(g, ALL, ALL, new Map(), [g.name], new Set());
  }
  return [d._meta, leaves];
}

// The base of every AArch64 Linux user space: leaves conditioned on nothing else belong to no optional feature.
export const BASE = ['FEAT_FP', 'FEAT_AdvSIMD'];

export function core_features(repo: string): string[] {
  const output = execFileSync('cargo', ['run', '--quiet', '--offline', '--locked', '--target-dir', 'build/features',
    '-p', 'armuser-core', '--example', 'list_features'], { cwd: repo, encoding: 'utf8' });
  const names = output.trim().split(/\s+/);
  if (BASE.some((b) => !names.includes(b))) fail('Missing base feature in the core feature table');
  return names;
}

// Deterministic draws named by a key: SplitMix64 started from the FNV-1a hash of the key's UTF-8 bytes, so that the same key gives the same words on every host.
const M64 = (1n << 64n) - 1n;
export class Draws {
  private s = 0xcbf29ce484222325n;
  constructor(key: string) {
    for (const b of Buffer.from(key, 'utf8')) this.s = ((this.s ^ BigInt(b)) * 0x100000001b3n) & M64;
  }
  private next(): bigint {
    this.s = (this.s + 0x9e3779b97f4a7c15n) & M64;
    let z = this.s;
    z = ((z ^ (z >> 30n)) * 0xbf58476d1ce4e5b9n) & M64;
    z = ((z ^ (z >> 27n)) * 0x94d049bb133111ebn) & M64;
    return z ^ (z >> 31n);
  }
  // k (0 to 32) random bits, from the top of one draw.
  bits(k: number): number {
    return Number(this.next() >> BigInt(64 - k));
  }
  // Fisher-Yates, in place.
  shuffle<T>(x: T[]): void {
    for (let i = x.length - 1; i > 0; i--) {
      const j = Number(this.next() % BigInt(i + 1));
      [x[i], x[j]] = [x[j], x[i]];
    }
  }
}

// Strings by code point, which for these ASCII names is the order of their UTF-16 units.
export const byCodePoint = (a: string, b: string): number => (a < b ? -1 : a > b ? 1 : 0);

// The features of the list, other than the base, that a leaf belongs to (sorted).
export function optional_features(leaf: Leaf, scope: string[] | Set<string>): string[] {
  const s = scope instanceof Set ? scope : new Set(scope);
  return [...leaf.feats].filter((f) => s.has(f) && !BASE.includes(f)).sort(byCodePoint);
}
