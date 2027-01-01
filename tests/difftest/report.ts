import fs from 'node:fs';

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

const argv = process.argv.slice(2);
const rows = [argv[0], ...argv.slice(2)].flatMap(readTable);
function status(r: Row): string {
  const f = int(col(r, 'fail')), rj = int(col(r, 'reject')), cs = int(col(r, 'cases'));
  if (f) return 'RED';
  if (opt(r, 'host_lacks')) return 'NOTCOMPARABLE';
  if (rj === cs) return 'REJECT';
  if (rj) return 'PARTIAL';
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
for (const f of [...nohost.keys()].sort(cmp)) print(`NOTCOMPARABLE (host_lacks=${f}): ${nohost.get(f)} forms`);
const count = (st: string): number => [...c].filter(([k]) => k.split('\t')[1] === st).reduce((n, [, v]) => n + v, 0);
const nred = count('RED'), nreject = count('REJECT'), npart = count('PARTIAL');
if (nred) print(`GATE RED: ${nred} forms RED`);
if (nreject) print(`GATE RED: ${nreject} REJECT`);
if (npart) print(`GATE RED: ${npart} forms PARTIAL (the decoder refuses some of their cases)`);
let code = 0;
if (nred || nreject || npart) code = 1;
else {
  const n = [...nohost.values()].reduce((a, b) => a + b, 0);
  print('GATE GREEN' + (nohost.size ? ` (${n} forms not comparable on this host)` : ''));
}
process.stdout.write(say);
process.exitCode = code;
