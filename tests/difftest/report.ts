import { parseArgs } from 'node:util';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

type Row = Map<string, string | null>;

function readTable(file: string): Row[] {
  const [names = [], ...rest] = fs.readFileSync(file, 'utf8').split(/\r?\n/).filter(Boolean).map((line) => line.split('\t'));
  return rest.map((r) => new Map(names.map((n, i) => [n, r[i] ?? null])));
}

class MissingColumn extends Error {}
function col(r: Row, name: string): string {
  if (!r.has(name)) throw new MissingColumn(name);
  const v = r.get(name);
  return v === null || v === undefined ? 'None' : v;
}
const opt = (r: Row, name: string): string => r.get(name) ?? '';
const cut = (s: string, n: number): string => [...s].slice(0, n).join('');
const cmp = (a: string, b: string): number => (a < b ? -1 : a > b ? 1 : 0);
function int(s: string): number {
  if (!/^\s*[+-]?\d+\s*$/.test(s)) throw new Error(`invalid literal for int() with base 10: '${s}'`);
  return Number(s);
}

// The text of a failed open: [Errno N] reason: 'path'.
function osMessage(e: any, file: string): string {
  const names: Record<string, string> = { ENOENT: 'No such file or directory', EISDIR: 'Is a directory', EACCES: 'Permission denied' };
  if (e && e.code in names) return `[Errno ${os.constants.errno[e.code as keyof typeof os.constants.errno]}] ${names[e.code]}: '${e.path ?? file}'`;
  return e instanceof Error ? e.message : String(e);
}

const { positionals: argv, values } = parseArgs({
  allowPositionals: true,
  options: {
    'host-features': { type: 'string' }, corpus: { type: 'string' },
    'require-all': { type: 'boolean' }, recorded: { type: 'string' },
  },
});
const rows = [argv[0], ...argv.slice(3)].flatMap((file) => {
  const table = readTable(file);
  if (!table.length) throw new Error(`empty result shard: ${file}`);
  return table;
});
function status(r: Row): string {
  const t = int(col(r, 'trials')), f = int(col(r, 'fail')), rj = int(col(r, 'reject')), cs = int(col(r, 'cases'));
  if (f) return 'RED';
  if (opt(r, 'host_lacks')) return 'NOTCOMPARABLE';
  if (rj === cs) return 'REJECT';
  if (rj) return 'PARTIAL';
  if (t < 50) return 'NODATA';
  return 'GREEN';
}
let out = 'status\tform\tkind\ttrials\tpass\tfail\tnative_fault_skips\tdetail\tfeatures\n';
let say = '';
const print = (...xs: (string | number)[]): void => { say += xs.join(' ') + '\n'; };
const nohost = new Map<string, number>();
const add = <K>(m: Map<K, number>, k: K, n: number): void => { m.set(k, (m.get(k) ?? 0) + n); };
const c = new Map<string, number>(), tr = new Map<string, number>(), mn = new Map<string, Map<string, number>>();
const pair = (a: string, b: string): string => a + '\t' + b;   // a Python tuple key: kind and status hold no tab
const sortedRows = rows.map((r) => ({ r, s: status(r), form: col(r, 'form') })).sort((a, b) => cmp(a.s, b.s) || cmp(a.form, b.form));
for (const { r, s } of sortedRows) {
  add(c, pair(col(r, 'kind'), s), 1);
  add(tr, pair(col(r, 'kind'), s), int(col(r, 'trials')));
  const feats = opt(r, 'features');
  out += [s, col(r, 'form'), col(r, 'kind'), col(r, 'trials'), col(r, 'pass'), col(r, 'fail'), col(r, 'skipped_native_fault'), cut(col(r, 'first_fail_or_reject_reason'), 120), feats || '-'].join('\t') + '\n';
  if (s === 'NOTCOMPARABLE') add(nohost, col(r, 'host_lacks'), 1);
  if (col(r, 'kind') === 'single') {
    const m = col(r, 'form').split(' ')[0];
    if (!mn.has(m)) mn.set(m, new Map());
    add(mn.get(m)!, s, 1);
  }
}
fs.writeFileSync(argv[1] + '_forms.tsv', out);
print('forms:', rows.length);
for (const k of [...c.keys()].sort((a, b) => { const [ka, sa] = a.split('\t'), [kb, sb] = b.split('\t'); return cmp(ka, kb) || cmp(sa, sb); })) {
  const [kind, s] = k.split('\t');
  print(`  ${kind.padEnd(6)} ${s.padEnd(7)} ${String(c.get(k)).padStart(5)} forms ${String(tr.get(k)).padStart(9)} trials`);
}
const red = [...mn.keys()].filter((m) => mn.get(m)!.get('RED')).sort(cmp);
print(`mnemonics (single forms): ${mn.size}, with a RED form: ${red.length}`);
print('RED mnemonics:', red.join(' '));
const baseBad: string[] = [];
const skip = argv.length > 2 && argv[2] === 'none';
const bp = argv.length > 2 ? argv[2] : path.join(import.meta.dirname, 'gate_baseline.tsv');
let base = new Set<string>();
const trials = new Map<string, number>();
if (!skip) {
  try {
    const b = readTable(bp);
    const green = new Set<string>();
    for (const r of b) if (col(r, 'status') === 'GREEN') {
      const key = pair(col(r, 'kind'), col(r, 'form'));
      green.add(key);
      if (values.recorded) trials.set(key, int(col(r, 'trials')));
    }
    base = green;
    if (!base.size) baseBad.push(`baseline ${bp} has no GREEN form`);
  } catch (e) {
    baseBad.push(e instanceof MissingColumn ? `baseline ${bp} lacks the column ${e.message}` : `baseline ${bp} unreadable: ${osMessage(e, bp)}`);
  }
}
const now = new Map<string, string>(), lacks = new Map<string, string>();
for (const r of rows) now.set(pair(col(r, 'kind'), col(r, 'form')), status(r));
for (const r of rows) if (opt(r, 'host_lacks')) lacks.set(pair(col(r, 'kind'), col(r, 'form')), col(r, 'host_lacks'));
const missing = new Set<string>();
function uncoveredForms(host?: string, corpus?: string): Map<string, Set<string>> {
  const blocked = new Map<string, Set<string>>();
  if (host === undefined && corpus === undefined) return blocked;
  if (!host || !corpus) throw new Error('--host-features and --corpus must be supplied together');
  const reported = new Map<string, boolean>();
  for (const line of fs.readFileSync(host, 'utf8').split(/\r?\n/)) {
    if (!line) continue;
    const [name, bit, extra] = line.split('\t');
    if (!name || reported.has(name) || extra !== undefined || (bit !== '0' && bit !== '1')) throw new Error(`invalid host feature: ${line}`);
    reported.set(name, bit === '1');
  }
  if (reported.get('FPSR_NZCV_WRITABLE')) print('Host stores FPSR[31:28] (NZCV). These four host bits were not compared.');
  const runnable = new Set<string>();
  for (const line of fs.readFileSync(corpus, 'utf8').split(/\r?\n/)) {
    if (!line) continue;
    const [kind, form, , , , , features = ''] = line.split('\t');
    const key = pair(kind, form);
    if (!base.has(key) || runnable.has(key)) continue;
    const absent = features.split(' ').filter((f) => reported.get(f) === false);
    if (!absent.length) {
      runnable.add(key);
      blocked.delete(key);
    } else {
      const names = blocked.get(key) ?? new Set<string>();
      for (const f of absent) names.add(f);
      blocked.set(key, names);
    }
  }
  for (const k of base) if (!runnable.has(k) && !blocked.has(k)) missing.add(k);
  return blocked;
}
const blocked = uncoveredForms(values['host-features'], values.corpus);
const absent = new Map<string, number>();
let uncovered = 0, compared = 0;
let listing = 'kind\tform\tabsent_features\n';
for (const k of [...base].sort(cmp)) {
  if (missing.has(k)) {
    baseBad.push(k.replace('\t', ' ') + ': baseline GREEN, missing from corpus');
    continue;
  }
  const names = blocked.get(k);
  if (names && now.has(k)) {
    if (now.get(k) !== 'NOTCOMPARABLE' || !names.has(lacks.get(k) ?? '')) {
      baseBad.push(`inconsistent host feature result for ${k}`);
    }
    uncovered++;
    for (const name of names) add(absent, name, 1);
    listing += `${k}\t${[...names].sort(cmp).join(' ')}\n`;
    continue;
  }
  if (now.get(k) === 'GREEN') compared++;
  else {
    const [kind, form] = k.split('\t');
    baseBad.push(`${kind} ${form}: baseline GREEN, now ${now.get(k) ?? 'MISSING'}${now.get(k) === 'NOTCOMPARABLE' ? ` (host_lacks=${lacks.get(k)})` : ''}`);
  }
}
// A recorded comparison must account for exactly the forms the live comparison lacks.
// Each replay writes form, vector count, passes and failures, without a header.
let recorded = 0;
if (values.recorded) {
  if (!values['require-all'] || skip) throw new Error('Recorded comparisons require a strict baseline');
  const expected = fs.readFileSync(values.recorded, 'utf8');
  if (listing !== expected) {
    print(listing);
    baseBad.push(`live coverage differs from ${values.recorded}`);
  } else {
    const required = [...blocked.keys()].map(key => {
      const [kind, form] = key.split('\t');
      const n = trials.get(key);
      if (kind !== 'single' || !n || n < 50) throw new Error(`Invalid recorded baseline: ${key}`);
      return `${form}\t${n}\t${n}\t0`;
    }).sort(cmp);
    for (const engine of ['native', 'wasm']) {
      const file = `recorded_${engine}.tsv`;
      const actual = fs.readFileSync(file, 'utf8').trimEnd().split('\n').sort(cmp);
      if (actual.join('\n') !== required.join('\n')) baseBad.push(`incomplete recorded comparison: ${file}`);
    }
    if (!baseBad.length) recorded = required.length;
  }
}
if (!skip) {
  fs.writeFileSync(argv[1] + '_uncovered.tsv', listing);
  const counts = [...absent.keys()].sort(cmp).map((f) => `${f}=${absent.get(f)}`);
  const forms = (n: number): string => `${n} ${n === 1 ? 'form' : 'forms'}`;
  print(`baseline coverage: ${forms(compared)} compared, ${forms(uncovered + missing.size)} not covered, absent features: ${counts.join(', ') || 'none'}` +
    (uncovered && !recorded ? ' (does not certify a release)' : '') +
    (missing.size ? `, missing from corpus: ${[...missing].map((k) => k.replace('\t', ' ')).join(', ')}` : ''));
  if (recorded) print(`Recorded hardware comparison: ${forms(recorded)} passed native and wasm32 replay`);
}
print(`baseline ${bp}: ${base.size} GREEN forms, ${baseBad.length} regressed or missing, ${[...now.keys()].filter((k) => now.get(k) === 'GREEN' && !base.has(k)).length} GREEN and new in this run`);
for (const f of [...nohost.keys()].sort(cmp)) print(`NOTCOMPARABLE (host_lacks=${f}): ${nohost.get(f)} forms`);
for (const m of baseBad.slice(0, 20)) print('  BASELINE RED', m);
const count = (st: string): number => [...c].filter(([k]) => k.split('\t')[1] === st).reduce((n, [, v]) => n + v, 0);
const nred = count('RED'), nreject = count('REJECT'), nnod = count('NODATA'), npart = count('PARTIAL');
if (nred) print(`GATE RED: ${nred} forms RED`);
if (nnod) print(`GATE RED: ${nnod} forms NODATA`);
if (nreject) print(`GATE RED: ${nreject} REJECT`);
if (npart) print(`GATE RED: ${npart} forms PARTIAL (the decoder refuses some of their cases)`);
if (baseBad.length) print(`GATE RED: ${baseBad.length} baseline GREEN forms not GREEN`);
// Only baseline forms can have a verified recording. Count every result, including new forms.
const incomplete = values['require-all'] && count('NOTCOMPARABLE') !== recorded;
if (incomplete) print('GATE RED: full coverage required');
let code = 0;
if (nred || nreject || nnod || npart || baseBad.length || incomplete) code = 1;
else if (!(skip ? count('GREEN') : compared)) { print('GATE RED: no form was compared'); code = 1; }
else {
  const n = [...nohost.values()].reduce((a, b) => a + b, 0);
  print('GATE GREEN' + (nohost.size ? ` (${n} forms not comparable on this host)` : ''));
}
process.stdout.write(say);
process.exitCode = code;
