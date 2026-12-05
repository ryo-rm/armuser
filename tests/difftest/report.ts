// report.ts RESULTS.tsv OUTPREFIX [BASELINE|none [subset]] : status per form + summary. GREEN = >=50 effective trials, 0 failures. RED = any failure.
// REJECT = the interpreter's decoder refuses every case of the form (a coverage gap, not a failure). NODATA = fewer than 50 effective trials (the CPU faulted): RED for the gate.
// PARTIAL = the decoder refuses some cases of the form and runs the rest: valid encodings would stop with SIGILL while the other cases keep the form's trials high. RED for the gate.
// NOTCOMPARABLE = the host does not report a feature of the form (the features column: the CPU lacks it, or the kernel hides it), so nothing was run: the form is listed
// by name with that feature as not comparable on this host. It is never GREEN.
// BASELINE (argv[3], default gate_baseline.tsv beside this script, committed): every form GREEN there must be GREEN in the run. A form that is NOTCOMPARABLE (the host does not report its feature), REJECT, NODATA or absent in the run is RED:
// a host that lacks a feature needs its own baseline, so that a hidden or unlisted feature never reads as a pass (a decoder table change that drops a leaf shows as REJECT, or as the form vanishing from the corpus). A missing or unreadable
// baseline is RED. Forms new in the run are listed, not RED. The baseline is the forms file of a full run: it records the features of each form.
// argv[3] = none skips the baseline (the smoke of tests/difftest/CMakeLists.txt, which runs its own corpus). argv[4] = subset: the run holds part of the corpus (run.sh with a selection), so only the forms
// in the run are checked against the baseline, and the status of every form is printed.
// The tables are tab-separated with a header line, read as CSV with the tab as delimiter (a field that begins with a double quote is quoted).
// Exit status: 0 = pass; 1 = fail (a form RED, NODATA or PARTIAL, a failed baseline check, or no form compared). Output files are written before exiting.
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

type Row = Map<string, string | null>;

// The records of a delimited file: fields split at the delimiter outside double quotes, "" inside quotes for one quote, blank lines skipped.
function records(text: string): string[][] {
  const out: string[][] = [];
  let row: string[] = [], field = '', quoted = false, inField = false, wasQuoted = false;
  const endField = (): void => { row.push(field); field = ''; inField = false; wasQuoted = false; };
  const endRow = (): void => {
    if (inField || row.length || wasQuoted) endField();
    if (row.length) out.push(row);
    row = [];
  };
  text = text.replace(/\r\n?/g, '\n');
  for (let i = 0; i < text.length; i++) {
    const ch = text[i];
    if (quoted) {
      if (ch === '"' && text[i + 1] === '"') { field += '"'; i++; }
      else if (ch === '"') quoted = false;
      else field += ch;
    } else if (ch === '"' && !inField) { quoted = true; inField = true; wasQuoted = true; }
    else if (ch === '\t') { inField = true; endField(); }
    else if (ch === '\n') endRow();
    else { field += ch; inField = true; }
  }
  endRow();
  return out;
}

// The rows as maps of the header's names: a short row leaves the rest null, as Python's csv.DictReader does.
function readTable(file: string): { names: string[]; rows: Row[] } {
  const [names = [], ...rest] = records(fs.readFileSync(file, 'utf8'));
  return { names, rows: rest.map((r) => new Map(names.map((n, i) => [n, i < r.length ? r[i] : null]))) };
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

const argv = process.argv.slice(2);
const { rows } = readTable(argv[0]);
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
const subset = argv.length > 3 && argv[3] === 'subset';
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
  if (subset) {
    const detail = s === 'RED' || s === 'REJECT' ? cut(col(r, 'first_fail_or_reject_reason'), 120) : s === 'NOTCOMPARABLE' ? 'the host does not report ' + col(r, 'host_lacks') : col(r, 'trials') + ' trials';
    print([s, col(r, 'form'), feats || '-', detail].join('\t'));
  }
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
if (!skip) {
  try {
    const b = readTable(bp).rows;
    const green = new Set<string>();
    for (const r of b) if (col(r, 'status') === 'GREEN') green.add(pair(col(r, 'kind'), col(r, 'form')));
    base = green;
    if (!base.size) baseBad.push(`baseline ${bp} has no GREEN form`);
  } catch (e) {
    baseBad.push(e instanceof MissingColumn ? `baseline ${bp} lacks the column ${e.message}` : `baseline ${bp} unreadable: ${osMessage(e, bp)}`);
  }
}
const now = new Map<string, string>(), lacks = new Map<string, string>();
for (const r of rows) now.set(pair(col(r, 'kind'), col(r, 'form')), status(r));
for (const r of rows) if (opt(r, 'host_lacks')) lacks.set(pair(col(r, 'kind'), col(r, 'form')), col(r, 'host_lacks'));
const byPair = (a: string, b: string): number => { const [ka, fa] = a.split('\t'), [kb, fb] = b.split('\t'); return cmp(ka, kb) || cmp(fa, fb); };
for (const k of [...base].sort(byPair)) {
  if (subset && !now.has(k)) continue;
  if (now.get(k) !== 'GREEN') {
    const [kind, form] = k.split('\t');
    baseBad.push(`${kind} ${form}: baseline GREEN, now ${now.get(k) ?? 'MISSING'}${now.get(k) === 'NOTCOMPARABLE' ? ` (host does not report ${lacks.get(k)})` : ''}`);
  }
}
print(`baseline ${bp}: ${base.size} GREEN forms, ${baseBad.length} regressed or missing, ${[...now.keys()].filter((k) => now.get(k) === 'GREEN' && !base.has(k)).length} GREEN and new in this run`);
for (const f of [...nohost.keys()].sort(cmp)) print(`not comparable on this host (it does not report ${f}): ${nohost.get(f)} forms`);
for (const m of baseBad.slice(0, 20)) print('  BASELINE RED', m);
const count = (st: string): number => [...c].filter(([k]) => k.split('\t')[1] === st).reduce((n, [, v]) => n + v, 0);
const nred = count('RED'), nnod = count('NODATA'), npart = count('PARTIAL');
if (nred) print(`GATE RED: ${nred} forms RED`);
if (nnod) print(`GATE RED: ${nnod} forms NODATA`);
if (npart) print(`GATE RED: ${npart} forms PARTIAL (the decoder refuses some of their cases)`);
if (baseBad.length) print(`GATE RED: ${baseBad.length} baseline GREEN forms not GREEN`);
let code = 0;
if (nred || nnod || npart || baseBad.length) code = 1;
else if (!count('GREEN')) { print('GATE RED: no form was compared'); code = 1; }
else {
  const n = [...nohost.values()].reduce((a, b) => a + b, 0);
  print('GATE GREEN' + (nohost.size ? ` (${n} forms not comparable on this host)` : ''));
}
process.stdout.write(say);
process.exitCode = code;
