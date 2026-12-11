// jit_trace.ts : the check of runs of compiled code with shared memory against the model proofs/core/CoreJit.tla (trace validation).
//
// Usage: node tools/jit_trace.ts --java JAVA --jar TLA2TOOLS --model proofs/core --out DIR [--max N] [--program THREADS_JIT_TRACE.js --case NAME ...]
//                                [--trace FILE.bin ...] [--env NAME=VALUE ...]
//   --program, --case NAME[@N]  run the traced build of tests/unit/test_threads.cpp (cmake/compiled_modules.cmake) once for each test case, in a process of
//                      its own, with ARMUSER_JIT_TRACE naming the file it writes the events to (crates/core/src/engine/trace.rs); the case must pass.
//                      N replaces --max for its trace.
//   --trace            check a file of events written before instead.
//   --max N            the events of a trace checked (default 6000): its prefix of N steps of the model, the trace cut there. A prefix of a behaviour
//                      is a behaviour, so a prefix that the model follows says nothing of what comes after it.
// For each trace: the events are turned into the steps of the model (below), written as the module Tr_NAME.tla with its configuration in DIR, beside
// copies of CoreJit.tla and CoreJitTrace.tla, and TLC searches for a behaviour of CoreJitTrace that takes them all.
// Exit status 0 when every trace is followed to its end; 1 when one is not (the first event no behaviour takes is printed, with the events of its thread
// before it), when a run fails, when a trace is empty, or when no trace was checked.
//
// The steps. The code records more than the model has steps for, and the converter folds that into the steps: a decoded page retired (RETIRE) belongs
// to the raise that follows it (a store of a running cpu, or an unmap, protect or write of the host: then whether the call waits for the cpus is
// whether the thread's next step is the end of a wait); the number Worker::known gives (WORKER with take 0) belongs to the release or the install
// that asked for it; the pass of a cpu and the collect at the end of a run are the step at the moment their collect reads the running flags
// (COLLECT); the call that quiet serves is the call that began (CALL_BEGIN); armu_engine_free drops the modules as part of its step; the steps of
// armu_jit_after_restore after its first event, and the restore of the other engines and of the slots, are the one step Restore, as is
// armu_jit_forget_slots with no restore before it; the first armu_engine_new at an address is the engine the model has from its start. Addresses
// become small numbers: engines, cpus, threads in order of appearance, decoded pages as the model picks them (the lowest free number), slots by their
// rank among the slots the trace names (the model takes the lowest free span, and every slot below a span taken in the run was in use, so the rank
// keeps the choice).
import fs from 'node:fs';
import path from 'node:path';
import { parse, tlc, record } from './tlc_trace.ts';
import type { Opts } from './tlc_trace.ts';

const KINDS = [
  '', 'RUN', 'END', 'END_IDLE', 'END_COLLECT', 'CHECK', 'PASS', 'DECODE', 'RETIRE', 'RAISE', 'WAIT', 'ENGINE_NEW', 'ENGINE_FREE', 'CPU_NEW', 'CPU_FREE',
  'FREE_PAGE', 'WORKER', 'TAKE', 'GIVE', 'RELEASE', 'DRAIN', 'LOAD', 'ENTER', 'LOOK', 'FIND', 'CMP', 'LOADED', 'STORE_SLOT', 'BYTES', 'SWAP_SLOT', 'CALL',
  'MISS', 'QUIET', 'INSTALL_CMP', 'HOLD', 'FORGET', 'SWEEP_RAISE', 'DROP_MODULES', 'QEND', 'RESTORE', 'RESTORE_END', 'FORGET_SLOTS', 'SLOTS',
  'INSTALL_SAME', 'CALL_BEGIN', 'COLLECT',
] as const;
const NONE = 0xffffffff;

type Raw = { i: number; kind: string; t: number; a: number[] };
type Step = { k: string; t: number; e: number; c: number; d: number; g: number; w: number; s: number; n: number; v: number; b: number; raw: Raw };

function readTrace(file: string): Raw[] {
  const b = fs.readFileSync(file);
  const w = new Uint32Array(b.buffer, b.byteOffset, b.length >>> 2);
  if (w.length < 4 || w[0] !== 0x52545241 || w[3] !== 8) throw new Error(`${file}: not a file of events`);
  if (w[2] !== 0) console.log(`${file}: ${w[2]} events dropped past the end of the buffer; the trace is its prefix`);
  const out: Raw[] = [];
  for (let i = 0; i < w[1]; i++) {
    const e = w.subarray(4 + 8 * i, 12 + 8 * i);
    const kind = KINDS[e[0]];
    if (kind === undefined || kind === '') throw new Error(`${file}: event ${i} of unknown kind ${e[0]}`);
    out.push({ i, kind, t: e[1], a: [...e.subarray(2)] });
  }
  return out;
}

// Numbers 1, 2, ... in order of first use.
class Ids {
  map = new Map<number, number>();
  of(x: number): number {
    let v = this.map.get(x);
    if (v === undefined) {
      v = this.map.size + 1;
      this.map.set(x, v);
    }
    return v;
  }
}

type Converted = { steps: Step[]; cut: string | null; consts: Record<string, string> };

function convert(raws: Raw[], max: number): Converted {
  const threads = new Ids(), engines = new Ids(), cpus = new Ids(), gpages = new Ids();
  // Slots by rank among those named.
  const named = new Set<number>();
  const span = (f: number, n: number) => {
    for (let k = 0; k < n; k++) named.add(f + k);
  };
  for (const r of raws) {
    const [a0, a1, a2, a3] = r.a;
    if (r.kind === 'TAKE' && a2 !== 0) span(a2, a0);
    if (r.kind === 'GIVE' || r.kind === 'RELEASE' || r.kind === 'LOAD') span(a0, a1);
    if (r.kind === 'ENTER' || r.kind === 'STORE_SLOT') named.add(a2);
    if (r.kind === 'SWAP_SLOT') for (const x of [a2, a3]) named.add(x);
    if (r.kind === 'CALL') named.add(a0);
    if (r.kind === 'FIND') named.add(a2);
    if (r.kind === 'LOADED') for (const x of [a1, a2]) named.add(x);
  }
  named.delete(0);
  named.delete(NONE);
  const ranks = new Map([...named].sort((x, y) => x - y).map((s, k) => [s, k + 1]));
  const slot = (s: number) => (s === 0 ? 0 : s === NONE ? -1 : ranks.get(s) ?? 0);
  const num = (w: number) => (w === NONE ? -1 : w);

  // Decoded pages: the lowest free number at a decode, freed when the page is.
  const live = new Map<number, number>(), pageG = new Map<number, number>();
  let maxLive = 1;
  const decode = (p: number) => {
    const used = new Set(live.values());
    let d = 1;
    while (used.has(d)) d++;
    live.set(p, d);
    maxLive = Math.max(maxLive, d);
    return d;
  };
  const page = (p: number) => live.get(p) ?? 0;

  const steps: Step[] = [];
  const inRun = new Set<number>(), seenEngine = new Set<number>(), runners = new Set<number>();
  const retired = new Map<number, number[]>(), callK = new Map<number, number>(), here = new Map<number, number>();
  const freeing = new Set<number>(), restoring = new Set<number>(), atCollect = new Map<number, string>();
  let restoreRound = false, maxW = 0, refused = false;
  const counts = { stores: 0, calls: 0, news: 0, restores: 0, misses: 0 };
  const callNames = new Set<string>();
  const NAMES = ['', 'enable', 'disable', 'install', 'clear'];
  let cut: string | null = null;
  // The next event of thread t after index i, past the releases a step makes.
  const nextOf = (i: number, t: number) => {
    for (let j = i + 1; j < raws.length; j++) {
      const r = raws[j];
      if (r.t !== t) continue;
      if (['RELEASE', 'GIVE', 'WORKER', 'FREE_PAGE', 'RETIRE', 'COLLECT'].includes(r.kind)) continue;
      return r;
    }
    return undefined;
  };
  const nextKind = (i: number, t: number, kind: string) => {
    for (let j = i + 1; j < raws.length; j++) if (raws[j].t === t && raws[j].kind === kind) return raws[j];
    return undefined;
  };

  for (let i = 0; i < raws.length && steps.length < max; i++) {
    const r = raws[i];
    const t = threads.of(r.t);
    const [a0, a1, a2] = r.a;
    const step = (k: string, f: Partial<Step> = {}) => steps.push({ k, t, e: 0, c: 0, d: 0, g: 0, w: 0, s: 0, n: 0, v: 0, b: 0, raw: r, ...f });
    if (freeing.has(t) && !['RELEASE', 'GIVE', 'WORKER', 'FREE_PAGE', 'DROP_MODULES', 'COLLECT'].includes(r.kind)) freeing.delete(t);
    if (restoring.has(t)) {
      if (r.kind === 'FREE_PAGE') live.delete(a0);
      if (r.kind === 'RESTORE_END') restoring.delete(t);
      continue;
    }
    switch (r.kind) {
      case 'RUN':
        inRun.add(t);
        runners.add(t);
        step('run', { e: engines.of(a0), c: cpus.of(a1) });
        break;
      case 'END':
        inRun.delete(t);
        step('end', { e: engines.of(a0) });
        break;
      case 'END_IDLE':
        step('runend');
        break;
      // The pass and the collect at the end of a run are one step of the model, at the moment the collect reads the running flags.
      case 'END_COLLECT':
        atCollect.set(t, 'runend');
        break;
      case 'COLLECT': {
        const k = atCollect.get(t);
        atCollect.delete(t);
        if (k !== undefined) step(k);
        break;
      }
      case 'CHECK':
        step('check', { c: cpus.of(a1) });
        break;
      case 'PASS':
        atCollect.set(t, 'pass');
        break;
      case 'DECODE': {
        const g = gpages.of(a2);
        pageG.set(a1, g);
        step('decode', { e: engines.of(a0), d: decode(a1), g });
        break;
      }
      case 'RETIRE':
        retired.set(t, [...(retired.get(t) ?? []), a1]);
        break;
      case 'RAISE': {
        const pages = retired.get(t) ?? [];
        retired.delete(t);
        const e = engines.of(a0);
        if (pages.length > 1) {
          cut = `event ${r.i}: one raise after ${pages.length} pages retired, which the model has as one page a step`;
          break;
        }
        const after = nextOf(i, r.t);
        if (after === undefined) {
          cut = `event ${r.i}: the trace ends before the event that says whether the raise waits`;
          break;
        }
        const wait = after.kind === 'WAIT' ? 1 : 0;
        counts.stores++;
        if (pages.length === 0) {
          if (inRun.has(t)) {
            cut = `event ${r.i}: a running cpu raised ATTN_CODE with no page retired`;
            break;
          }
          step('hraise', { e, b: wait });
        } else {
          const g = pageG.get(pages[0]) ?? 0;
          step(inRun.has(t) ? 'store' : 'hretire', { e, g, b: wait });
        }
        break;
      }
      case 'WAIT':
        step('wait');
        break;
      case 'ENGINE_NEW':
        if (seenEngine.has(a0)) {
          counts.news++;
          step('enew', { e: engines.of(a0) });
        } else {
          seenEngine.add(a0);
          engines.of(a0);
        }
        break;
      case 'ENGINE_FREE':
        freeing.add(t);
        step('efree', { e: engines.of(a0) });
        break;
      case 'CPU_NEW':
        step('cnew', { e: engines.of(a0), c: cpus.of(a1) });
        break;
      case 'CPU_FREE':
        step('cfree', { e: engines.of(a0), c: cpus.of(a1) });
        break;
      case 'FREE_PAGE':
        live.delete(a0);
        break;
      case 'WORKER':
        if (a0 === 1) {
          maxW = Math.max(maxW, num(a1));
          const enter = nextKind(i, r.t, 'ENTER');
          if (a1 !== NONE && enter === undefined) {
            cut = `event ${r.i}: the trace ends before the entry the number is for`;
            break;
          }
          step('worker', { w: num(a1), d: a1 === NONE || enter === undefined ? 0 : page(enter.a[0]) });
        } else {
          here.set(t, num(a1));
        }
        break;
      case 'TAKE':
        maxW = Math.max(maxW, a1);
        step('take', { s: slot(a2), n: a0 });
        break;
      case 'GIVE':
        step('give', { s: slot(a0), n: a1 });
        break;
      case 'RELEASE':
        step('release', { s: slot(a0), n: a1, v: a2, w: here.get(t) ?? -1 });
        break;
      case 'DRAIN':
        step('drain', { w: a0, n: a1 });
        break;
      case 'LOAD':
        if (a2 === 0) refused = true;
        step('load', { s: slot(a0), n: a1, b: a2 });
        break;
      case 'ENTER':
        step('enter', { d: page(a0), w: a1, s: slot(a2) });
        break;
      case 'LOOK':
        step('look', { d: page(a0), w: a1, b: a2 });
        break;
      case 'FIND':
        step('find', { e: engines.of(a0), b: a1, s: slot(a2) });
        break;
      case 'CMP':
        step('cmp', { b: a0 === 0 ? 1 : 0 });
        break;
      case 'LOADED':
        step('loaded', { e: engines.of(a0) });
        break;
      case 'STORE_SLOT':
        step('sstore', { d: page(a0), w: a1, s: slot(a2) });
        break;
      case 'BYTES':
        step('bytes', { d: page(a0), w: a1 });
        break;
      case 'SWAP_SLOT':
        step('swap', { d: page(a0), w: a1, s: slot(a2) });
        break;
      case 'CALL':
        step('call', { s: slot(a0) });
        break;
      case 'MISS':
        counts.misses++;
        step('miss', { d: page(a0), b: a1 });
        break;
      case 'CALL_BEGIN':
        callK.set(t, a1);
        break;
      case 'QUIET': {
        const k = callK.get(t) ?? 0;
        callNames.add(NAMES[k]);
        if (k !== 3) counts.calls++;
        step('quiet', { e: engines.of(a0), v: k, b: a1 });
        break;
      }
      case 'INSTALL_CMP': {
        counts.calls++;
        callNames.add('install');
        const w = a1 === 1 ? nextKind(i, r.t, 'WORKER') : undefined;
        if (a1 === 1 && w === undefined) {
          cut = `event ${r.i}: the trace ends before the number of the worker that installs`;
          break;
        }
        step('icmp', { e: engines.of(a0), b: a1, w: w === undefined ? -1 : num(w.a[1]) });
        break;
      }
      case 'INSTALL_SAME':
        break;
      case 'HOLD':
        step('hold', { c: cpus.of(a1), b: a2 });
        break;
      case 'FORGET':
        step('forget', { d: page(a0) });
        break;
      case 'SWEEP_RAISE':
        step('sraise');
        break;
      case 'DROP_MODULES':
        if (!freeing.has(t)) step('drop');
        break;
      case 'QEND':
        step('qend');
        break;
      case 'RESTORE':
        restoring.add(t);
        if (!restoreRound) {
          restoreRound = true;
          counts.restores++;
          step('restore');
        }
        break;
      case 'RESTORE_END':
        break;
      case 'FORGET_SLOTS':
        // Outside a restore, the numbers and the range go back while no engine lives (test_threads.cpp, engine_new): the model's Restore.
        if (!restoreRound) {
          restoreRound = true;
          counts.restores++;
          step('restore');
        }
        break;
      case 'SLOTS':
        restoreRound = false;
        if (steps.length > 0 && a1 !== 0 && ranks.size > a1) cut = `event ${r.i}: a range of ${a1} slots, fewer than the trace names`;
        break;
      default:
        throw new Error(`no step for ${r.kind}`);
    }
    if (cut !== null) break;
  }
  const nthreads = threads.map.size;
  const range = (n: number, from = 1) => `{${Array.from({ length: Math.max(n, 0) }, (_, k) => k + from).join(', ')}}`;
  const freeOnly = Array.from({ length: nthreads }, (_, k) => k + 1).filter((x) => !runners.has(x));
  const consts: Record<string, string> = {
    Threads: range(nthreads),
    FreeOnly: `{${freeOnly.join(', ')}}`,
    Nums: range(maxW + 1, 0),
    Slots: range(Math.max(ranks.size, 1)),
    Pages: range(Math.max(gpages.map.size, 1)),
    Decoded: range(maxLive),
    MaxVer: String(counts.stores + 1),
    Engines: range(Math.max(engines.map.size, 1)),
    Headers: '{1}',
    ModCount: '1',
    MaxNew: String(counts.news),
    MaxStores: String(counts.stores),
    MaxCalls: String(counts.calls),
    Calls: `{${[...callNames].filter((x) => x !== '').map((x) => `"${x}"`).join(', ')}}`,
    MaxRestores: String(counts.restores),
    MaxRedo: String(counts.misses),
    Compile: 'FALSE',
    Links: 'FALSE',
    HostRefuses: refused ? 'TRUE' : 'FALSE',
    Avoid: '{}',
    Mut: '{}',
    NoT: '0',
    Track: 'FALSE',
    ProbeTag: '"none"',
    TrCpus: range(Math.max(cpus.map.size, 1)),
  };
  return { steps, cut, consts };
}

// The trace in a directory of its own: CoreJitTraceData.tla, which CoreJitTrace extends, its configuration, and copies of the two models.
function writeModule(dir: string, model: string, c: Converted) {
  fs.mkdirSync(dir, { recursive: true });
  for (const f of ['CoreJit.tla', 'CoreJitTrace.tla']) fs.copyFileSync(path.join(model, f), path.join(dir, f));
  const rec = (s: Step) => `[k |-> "${s.k}", t |-> ${s.t}, e |-> ${s.e}, c |-> ${s.c}, d |-> ${s.d}, g |-> ${s.g}, w |-> ${s.w}, s |-> ${s.s}, n |-> ${s.n}, v |-> ${s.v}, b |-> ${s.b}]`;
  const mod = [
    '---- MODULE CoreJitTraceData ----',
    'EXTENDS Integers',
    '\\* Written by tools/jit_trace.ts from a run of the traced build of tests/unit/test_threads.cpp.',
    `TrCpus == ${c.consts.TrCpus}`,
    `Trace == <<\n${c.steps.map(rec).join(',\n')}\n>>`,
    '====',
    '',
  ].join('\n');
  fs.writeFileSync(path.join(dir, 'CoreJitTraceData.tla'), mod);
  const consts = Object.entries(c.consts)
    .filter(([k]) => k !== 'TrCpus')
    .map(([k, v]) => `  ${k} = ${v}`);
  const cfg = [
    'INIT TInit',
    'NEXT TNext',
    'CONSTANTS',
    ...consts,
    '  Cpus <- TrCpus',
    '  AnyCpu <- TRUE',
    '  KeyMisses <- TRUE',
    'INVARIANTS TraceNotDone Reached NoViolation NumbersApart NumbersOfRunners SlotsAddUp RefsSound TablesMatchMap PendingFree CurFresh',
    'CHECK_DEADLOCK FALSE',
    '',
  ].join('\n');
  fs.writeFileSync(path.join(dir, 'CoreJitTrace.cfg'), cfg);
}

type Outcome = { ok: boolean; text: string };

// The heap of TLC, stated rather than a share of the machine's memory: half of what a CI runner of 16 GB has. A trace of 100000 steps needs
// between 3 and 4 GB of it, and the longest checks stop there (cmake/compiled_modules.cmake).
const TLC_HEAP = '-Xmx8g';

function check(opts: Opts, name: string, raws: Raw[]): Outcome {
  if (raws.length === 0) return { ok: false, text: `${name}: no events` };
  const c = convert(raws, opts.max);
  if (c.steps.length === 0) return { ok: false, text: `${name}: no steps` };
  const dir = path.join(opts.out, name);
  writeModule(dir, opts.model, c);
  const show = (s: Step) => `  #${s.raw.i} ${s.raw.kind} ${s.raw.a.map((x) => x.toString(16)).join(' ')} -> ${s.k} t${s.t} e${s.e} c${s.c} d${s.d} g${s.g} w${s.w} s${s.s} n${s.n} v${s.v} b${s.b}`;
  const head = (secs: string) => `${name}: ${raws.length} events recorded, ${c.steps.length} steps checked${c.cut ? ` (cut at ${c.cut})` : ''}, ${secs} s`;
  return tlc(opts, dir, 'CoreJitTrace', TLC_HEAP, head, { list: c.steps, show, near: (s, bad) => s.t === bad?.t, which: 'the steps of its thread before it' });
}

function main() {
  const opts = parse(process.argv.slice(2));
  fs.mkdirSync(opts.out, { recursive: true });
  const recorded = record(opts, ['node', opts.program], 'ARMUSER_JIT_TRACE');
  let ok = recorded.ok;
  for (const [name, file, max] of recorded.files) {
    const o = check({ ...opts, max }, name, readTrace(file));
    console.log(o.text);
    ok &&= o.ok;
  }
  if (recorded.files.length === 0) {
    console.log('no trace checked');
    ok = false;
  }
  process.exit(ok ? 0 : 1);
}

main();
