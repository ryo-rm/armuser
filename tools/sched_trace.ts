// sched_trace.ts : the check of runs of guest threads on workers against the scheduler model proofs/sched/ArmuserSched.tla (trace validation).
//
// Usage: node tools/sched_trace.ts --java JAVA --jar TLA2TOOLS --model proofs/sched --out DIR [--max N] [--program LINUX_UNIT_TRACE --case NAME ...]
//                                  [--trace FILE.bin ...] [--env NAME=VALUE ...]
//   --program, --case NAME[@N]  run the traced build of tests/unit/linux/workers.cpp (cmake/tests.cmake) once for each test case, in a process of its own,
//                      with ARMUSER_SCHED_TRACE naming the file it writes the events of each run to (crates/linux/src/trace.rs); the case must pass.
//                      N replaces --max for its runs, which may then be cut there; a run of a case without N must reach its end within --max.
//   --trace            check a file of events written before instead; its runs must reach their end within --max.
//   --max N            the steps of the model checked of a run (default 6000): the trace cut there, which is printed. A prefix of a behaviour is a
//                      behaviour, so a prefix that the model follows says nothing of what comes after it.
// Each run of a file with workers attached is one trace: its events are turned into the steps of ArmuserSchedTrace.tla (below), written as the module
// ArmuserSchedTraceData.tla with its configuration in DIR/NAME.K, beside copies of the two models, and TLC searches for a behaviour that takes them all.
// A run without workers is not checked. Exit status 0 when every trace is followed to its end; 1 when one is not (the first event no behaviour takes is
// printed, with the steps of its thread before it), when a run fails, when a file holds no run with workers, when a trace is empty, when a run that
// must reach its end is cut (at --max, or by events dropped past the end of the record) or does not end with a step's end, or when no trace was
// checked.
//
// The steps. An iteration of the loop is the events from its BEGIN to its END: its branch is the worker of its thread, its wait, and what happened in it
// (ENDED, DELIVER, DISPATCH, TURN); an iteration in which a thread found no free worker takes no step. What a worker posted (POST) is a step where the
// stepping thread took it: a take while the workers stop (QUIESCE) comes before the iteration that stops them, or before the last iteration of a step
// whose end stops them, as the model makes the stop in that iteration; a take while an iteration waits for a post comes after it. A stop request's end
// taken while the workers stop is part of that stop and takes no step. The call a worker posted is the one its thread's turn handles later (ENDED),
// with its futex word, the clear-child-tid word of a clone and the count of a wake; a call no turn handles is any call. A system call the model does
// not have fails the check. Threads become the model's numbers: the initial thread 1, each thread clone makes (NEW) the next. Charges: a step with a
// budget of 1 is checked for which iterations were charged, for the slices given (1, or more than was left) and for what each slice gave back
// (POST, and for the slices an iteration stopped, the sum of theirs; what a slice ran past what it was given counts as 0); one without a budget for none of these, which the model charges nothing; any
// other budget is not in the units of the model, and its run is refused. Each REFUND must take what the POSTs before it gave back, and
// an iteration must begin with nothing left to take. Whether a call
// was handled beside the workers (ENDED) must be what the model's Alongside says of it, and the check stops there and fails otherwise; a futex wait
// may go on beside them or stop them, and the iteration must do what the code did.
import fs from 'node:fs';
import path from 'node:path';
import { parse, record, tlc } from './tlc_trace.ts';
import type { Opts } from './tlc_trace.ts';

const KINDS = ['', 'STEP', 'STEP_END', 'BEGIN', 'END', 'POST', 'ENDED', 'DISPATCH', 'TURN', 'DELIVER', 'QUIESCE', 'QUIESCE_END', 'NEW', 'REFUND'] as const;
const EVENT = 10;
const ENDS = ['', 'svc', 'yield', 'stop', 'fault', 'error', 'other'];
const WAITS: Record<number, string> = { 0: 'none', 1: 'retry', 2: 'poll', 3: 'futex', 4: 'sleep', 5: 'hostcall', 6: 'held', 7: 'vfork', 9: 'gone' };
// armu_linux_outcome.kind (include/armuser/linux.h) and ARMU_STOP_DEADLOCK.
const EXIT = 1, SIGNAL = 2, STOP = 3, YIELD = 4, WAIT = 5, DEADLOCK = 2;

type Raw = { i: number; kind: string; a: number[] };
type Step = {
  kind: string; t: number; rk: string; op: string; a: number; n: number; g: number; ch: number; qb: number; bs: number; b: number; w: number; r: string; wk: string; ek: string; raw: Raw;
};
// A call of the model: its name, its futex word or clear-child-tid word (a; 0 for none, -1 for any) and the count of a wake (n; -2 for MaxTasks,
// -1 for any).
type Call = { op: string; a: number; n: number };
const CLONE_CHILD_CLEARTID = 0x200000;

// The runs of a file: each a head of four words ("ARTS", the events, those dropped, EVENT) and its events.
function readRuns(file: string): { raws: Raw[]; dropped: number }[] {
  const b = fs.readFileSync(file);
  const w = new Uint32Array(b.buffer, b.byteOffset, b.length >>> 2);
  const runs: { raws: Raw[]; dropped: number }[] = [];
  let at = 0;
  while (at < w.length) {
    if (w.length - at < 4 || w[at] !== 0x53545241 || w[at + 3] !== EVENT) throw new Error(`${file}: not a file of events at word ${at}`);
    const n = w[at + 1];
    const out: Raw[] = [];
    for (let i = 0; i < n; i++) {
      const e = w.subarray(at + 4 + EVENT * i, at + 4 + EVENT * (i + 1));
      const kind = KINDS[e[0]];
      if (kind === undefined || kind === '') throw new Error(`${file}: event ${i} of unknown kind ${e[0]}`);
      out.push({ i, kind, a: [...e.subarray(1)] });
    }
    runs.push({ raws: out, dropped: w[at + 2] });
    at += 4 + EVENT * n;
  }
  return runs;
}

// The call of the model for a system call (x8, and x1 for futex), or null for one the model does not have.
function callOf(nr: number, x1: number): string | null {
  switch (nr) {
    case 64: case 113: case 172: case 178: return 'nop'; // write, clock_gettime, getpid, gettid: no state of the model, handled beside the workers
    case 73: return 'ppoll';
    case 93: return 'exit';
    case 94: return 'exit_group';
    case 101: return 'nanosleep';
    case 124: return 'sched_yield';
    case 220: return 'clone_thread';
    case 98: {
      const op = x1 & 127;
      if (op === 0 || op === 9) return 'futex_wait';
      // A wake of a shared futex stops the workers, which the model's wake does not.
      if ((op === 1 || op === 10) && (x1 & 128) !== 0) return 'futex_wake';
      return null;
    }
    default: return null;
  }
}
// The calls of the model handled beside the workers (Alongside of the model, alongside in crates/linux/src/workers.rs). A futex wait may be either.
const BESIDE = new Set(['nop', 'nanosleep', 'sched_yield', 'futex_wake']);

function resultOf(result: number, reason: number): string {
  if (result === 0) return 'run';
  if (result === EXIT || result === SIGNAL) return 'exit';
  if (result === STOP && reason === DEADLOCK) return 'deadlock';
  return `stop ${result} ${reason}`;
}
function returnOf(r: number, result: number, reason: number): string {
  if (r === YIELD) return 'yield';
  if (r === WAIT) return 'wait';
  return resultOf(result, reason);
}

// left: the events after the last one turned into steps, when the steps reached the most checked.
type Converted = { steps: Step[]; cut: string | null; consts: Record<string, string>; skip: string | null; left: number };

function convert(raws: Raw[], max: number): Converted {
  const ids = new Map<number, number>();
  const id = (tid: number) => ids.get(tid) ?? 0;
  const steps: Step[] = [];
  let budget: number | null = null, workers = 0, cut: string | null = null;
  let iter: { tid: number; t: number; worker: number; wait: number; ended?: number[]; dispatch?: number; turn?: number[]; deliver?: boolean; qb: number; bs: number } | null = null;
  let stopping = false, lastIter = -1, result = 0, reason = 0, back = 0;
  let later: Step[] = [];
  const blank = (r: Raw, f: Partial<Step>): Step => ({ kind: '', t: 0, rk: '', op: '', a: -1, n: -1, g: -1, ch: -1, qb: -1, bs: -1, b: -1, w: 0, r: '', wk: '', ek: '', raw: r, ...f });
  // Futex words and clear-child-tid words become the model's addresses 1, 2, ... in order of first use.
  const addrs = new Map<string, number>();
  const addr = (lo: number, hi: number) => {
    const k = `${hi}:${lo}`;
    if (!addrs.has(k)) addrs.set(k, addrs.size + 1);
    return addrs.get(k) ?? 0;
  };
  // The call of the words of ENDED (crates/linux/src/trace.rs, call_words): end, x8, x1, x0 low, x0 high, x2, x4 low, x4 high.
  const call = (v: number[]): Call | null => {
    const op = callOf(v[1], v[2]);
    if (op === null) return null;
    if (op === 'futex_wait') return { op, a: addr(v[3], v[4]), n: -1 };
    if (op === 'futex_wake') return { op, a: addr(v[3], v[4]), n: v[5] === 1 ? 1 : -2 };
    if (op === 'clone_thread') return { op, a: (v[3] & CLONE_CHILD_CLEARTID) !== 0 ? addr(v[6], v[7]) : 0, n: -1 };
    return { op, a: -1, n: -1 };
  };
  // The call handled at the next turn of thread tid that handles what its worker posted.
  const handled = (from: number, tid: number): Call | null | undefined => {
    for (let j = from + 1; j < raws.length; j++) {
      const b = raws[j];
      if (b.kind !== 'BEGIN' || b.a[0] !== tid || b.a[1] !== 2) continue;
      for (let k = j + 1; k < raws.length && raws[k].kind !== 'END'; k++) if (raws[k].kind === 'ENDED') return call(raws[k].a);
      return undefined;
    }
    return undefined;
  };
  let i = 0;
  for (; i < raws.length && steps.length < max && cut === null; i++) {
    const r = raws[i];
    const [a0, a1, a2, a3, a4] = r.a;
    switch (r.kind) {
      case 'STEP': {
        const b = a0 + a1 * 2 ** 32;
        if (budget !== null && b !== budget) return { steps, cut, left: 0, consts: {}, skip: `event ${r.i}: steps of budgets ${budget} and ${b}, which the model has as one constant` };
        budget = b;
        workers = Math.max(workers, a2);
        if (ids.size === 0) ids.set(a3, 1);
        steps.push(blank(r, { kind: steps.length === 0 ? 'start' : 'resume' }));
        break;
      }
      case 'BEGIN':
        // The top of the loop takes back all that the slices that ended gave back (take_refund), as the model's Step does.
        if (back !== 0) {
          cut = `event ${r.i}: an iteration that begins with ${back} given back by slices and not taken off the step's charges`;
          break;
        }
        iter = { tid: a0, t: id(a0), worker: a1, wait: a2, qb: 0, bs: -1 };
        break;
      case 'ENDED': {
        if (iter) iter.ended = [a0, a1, a2];
        const op = ENDS[a0] === 'svc' ? callOf(a1, a2) : null;
        if (iter && op === 'futex_wait') iter.bs = r.a[8];
        else if (op !== null && (r.a[8] === 1) !== BESIDE.has(op)) {
          cut = `event ${r.i}: a ${op} handled ${r.a[8] === 1 ? 'beside the workers' : 'with the workers stopped'}, which the model does not have`;
        }
        break;
      }
      case 'DISPATCH':
        if (iter === null || iter.tid !== a0) throw new Error(`event ${r.i}: a hand-out of thread ${a0} outside its turn`);
        iter.dispatch = a1;
        break;
      case 'TURN':
        if (iter) iter.turn = [a0, a1, a2];
        break;
      case 'DELIVER':
        if (iter) iter.deliver = true;
        break;
      case 'QUIESCE':
        stopping = true;
        break;
      case 'QUIESCE_END':
        stopping = false;
        break;
      case 'NEW':
        ids.set(a0, ids.size + 1);
        break;
      case 'REFUND':
        if ((a0 | 0) !== back) throw new Error(`event ${r.i}: a refund of ${a0} after posts that gave back ${back}`);
        back = 0;
        break;
      case 'POST': {
        back += a2 | 0;
        // Without a budget the model charges nothing, so what a slice gives back is not checked. A slice of the model runs at most what it was
        // given: what one ran past it (a negative give-back, the core's slack) is charged by the code and checked only by the REFUND that takes it.
        const b = budget === 0 ? -1 : Math.max(a2 | 0, 0);
        const ek = ENDS[a1] ?? 'other';
        if (stopping && ek === 'stop') {
          // Part of the stop: what the slices an iteration stopped gave back is checked with the iteration. At the end of a step it is not counted.
          if (iter !== null) iter.qb += Math.max(a2 | 0, 0);
          break;
        }
        let c: Call | null | undefined = { op: '', a: -1, n: -1 };
        if (ek === 'svc') {
          c = handled(i, a0);
          // A call no turn handles (the run ended first, or the trace does) is any call.
          if (c === null) {
            cut = `event ${r.i}: a system call the model does not have`;
            break;
          }
        }
        const s = blank(r, { kind: 'post', t: id(a0), ek, b, ...(c ?? { op: '', a: -1, n: -1 }) });
        // A take at the end of a step that stops the workers: before the last iteration, which the model ends with that stop.
        if (stopping && iter === null && lastIter >= 0) {
          steps.splice(lastIter, 0, s);
          lastIter++;
        } else if (iter !== null && !stopping) {
          // Taken while the turn of a thread on a worker waited for a post, or while the thread found no free worker: the iteration took its
          // branch before, and the take comes after it.
          later.push(s);
        } else {
          steps.push(s);
        }
        break;
      }
      case 'END': {
        if (iter === null) throw new Error(`event ${r.i}: the end of an iteration that did not begin`);
        const it = iter;
        iter = null;
        [result, reason] = [a1, a2];
        let rk: string, op = '', g = -1;
        if (it.worker === 1) rk = 'running';
        else if (it.worker === 2) {
          rk = 'ended';
          if (!it.ended) throw new Error(`event ${r.i}: the turn of a thread back from a worker recorded no end`);
          op = ENDS[it.ended[0]] ?? 'other';
        } else if (it.wait === 3 || it.wait === 4 || it.wait === 7) rk = 'unpark';
        else if (it.wait === 6) rk = 'held';
        else if (it.deliver) rk = 'deliver';
        else if (it.dispatch !== undefined) {
          rk = 'dispatch';
          if (budget === 1) g = Math.min(it.dispatch, 2);
        } else if (it.turn) {
          const ek = ENDS[it.turn[0]] ?? 'other';
          if (ek === 'svc') {
            rk = 'svc';
            const c = callOf(it.turn[1], it.turn[2]);
            if (c === null) {
              cut = `event ${r.i}: a system call the model does not have`;
              break;
            }
            op = c;
          } else {
            rk = 'user';
            op = ek === 'fault' ? 'fault' : 'none';
          }
        } else {
          // No free worker: the thread keeps its turn, and the model takes no step.
          steps.push(...later);
          later = [];
          break;
        }
        const ch = budget === 0 ? -1 : a4 > 0 ? 1 : 0;
        steps.push(blank(r, { kind: 'iter', t: it.t, rk, op, g, ch, qb: budget === 0 ? -1 : it.qb, bs: it.bs, w: a0, r: resultOf(a1, a2), wk: WAITS[a3] ?? `wait ${a3}` }));
        lastIter = steps.length - 1;
        steps.push(...later);
        later = [];
        break;
      }
      case 'STEP_END':
        steps.push(blank(r, { kind: 'stop', r: returnOf(a0, result, reason) }));
        break;
      default:
        throw new Error(`no step for ${r.kind}`);
    }
  }
  if (workers === 0) return { steps, cut, left: 0, consts: {}, skip: 'no worker attached' };
  if (budget !== 0 && budget !== 1) return { steps, cut, left: 0, consts: {}, skip: `a budget of ${budget}, which is not in the units of the model` };
  const range = (n: number) => `{${Array.from({ length: n }, (_, k) => k + 1).join(', ')}}`;
  const consts: Record<string, string> = {
    MaxTasks: String(Math.max(ids.size, 1)),
    NPipes: '0', Cap: '1', PipeBuf: '1', MaxLen: '1', MaxBytes: '0', MaxDup: '1', Calls: '256', MaxFrames: '0',
    Ops: '{"nop", "ppoll", "clone_thread", "exit", "exit_group", "sched_yield", "futex_wait", "futex_wake", "nanosleep", "fault", "store"}',
    KillSigs: '{}', CatchSigs: '{}', Dispositions: '{"dfl"}',
    FixThreadExit: 'TRUE', HostStops: 'FALSE', Budget: String(budget), FixNotify: 'TRUE', FixCharge: 'TRUE', Addrs: range(Math.max(addrs.size, 1)), Bits: '{1}',
    Workers: String(workers), FixSliceBudget: 'TRUE', FixHandOut: 'TRUE', FixDrain: 'TRUE', FixQuiesce: 'TRUE', FixLentOut: 'TRUE', FixRetryHome: 'TRUE',
    FixRefund: 'TRUE', FixFutexLoad: 'TRUE',
  };
  return { steps, cut, consts, skip: null, left: raws.length - i };
}

// The trace in a directory of its own: ArmuserSchedTraceData.tla, which ArmuserSchedTrace extends, its configuration, and copies of the two models.
function writeModule(dir: string, model: string, c: Converted) {
  fs.mkdirSync(dir, { recursive: true });
  for (const f of ['ArmuserSched.tla', 'ArmuserSchedTrace.tla']) fs.copyFileSync(path.join(model, f), path.join(dir, f));
  const str = (x: string) => `"${x}"`;
  const rec = (s: Step) =>
    `[kind |-> ${str(s.kind)}, t |-> ${s.t}, rk |-> ${str(s.rk)}, op |-> ${str(s.op)}, a |-> ${s.a}, n |-> ${s.n}, g |-> ${s.g}, ch |-> ${s.ch}, qb |-> ${s.qb}, bs |-> ${s.bs}, b |-> ${s.b}, w |-> ${s.w}, r |-> ${str(s.r)}, wk |-> ${str(s.wk)}, ek |-> ${str(s.ek)}]`;
  const mod = [
    '---- MODULE ArmuserSchedTraceData ----',
    'EXTENDS Integers',
    '\\* Written by tools/sched_trace.ts from a run of the traced build of tests/unit/linux/workers.cpp.',
    `Trace == <<\n${c.steps.map(rec).join(',\n')}\n>>`,
    '====',
    '',
  ].join('\n');
  fs.writeFileSync(path.join(dir, 'ArmuserSchedTraceData.tla'), mod);
  const cfg = [
    'INIT TInit',
    'NEXT TNext',
    'CONSTANTS',
    ...Object.entries(c.consts).map(([k, v]) => `  ${k} = ${v}`),
    'INVARIANTS TraceNotDone Reached DeadlockSound WaitSound StepBound Quiet ChargeExact YieldFull FutexFresh',
    'CHECK_DEADLOCK FALSE',
    '',
  ].join('\n');
  fs.writeFileSync(path.join(dir, 'ArmuserSchedTrace.cfg'), cfg);
}

type Outcome = { ok: boolean; text: string };

// The heap of TLC: the longest trace checked here needs well under it.
const TLC_HEAP = '-Xmx4g';

// A run of a case that may be cut (cutOk) is checked as far as it goes; any other must be whole, and end with the end of a step.
function check(opts: Opts, name: string, run: { raws: Raw[]; dropped: number }, max: number, cutOk: boolean): Outcome | null {
  const raws = run.raws;
  if (raws.length === 0) return { ok: false, text: `${name}: no events` };
  const c = convert(raws, max);
  if (c.skip !== null) return c.skip === 'no worker attached' ? null : { ok: false, text: `${name}: ${c.skip}` };
  if (c.cut !== null) return { ok: false, text: `${name}: ${c.cut}, which the check cannot follow` };
  if (c.steps.length === 0) return { ok: false, text: `${name}: no steps` };
  if (c.left !== 0 || run.dropped !== 0) {
    const why = `cut after ${c.steps.length} steps: ${c.left} of ${raws.length} events past --max, ${run.dropped} dropped past the end of the record`;
    if (!cutOk) return { ok: false, text: `${name}: ${why}, and this run must reach its end` };
    console.log(`${name}: ${why}`);
  } else if (!cutOk && c.steps[c.steps.length - 1]?.kind !== 'stop') {
    return { ok: false, text: `${name}: the run does not end with the end of a step` };
  }
  const dir = path.join(opts.out, name);
  writeModule(dir, opts.model, c);
  const show = (s: Step) => `  #${s.raw.i} ${s.raw.kind} ${s.raw.a.slice(0, 5).join(' ')} -> ${s.kind} t${s.t} ${s.rk} ${s.op} a${s.a} n${s.n} g${s.g} ch${s.ch} qb${s.qb} bs${s.bs} b${s.b} w${s.w} ${s.r} ${s.wk} ${s.ek}`;
  return tlc(opts, dir, 'ArmuserSchedTrace', TLC_HEAP, (secs) => `${name}: ${raws.length} events recorded, ${c.steps.length} steps checked, ${secs} s`, {
    list: c.steps,
    show,
    near: (s, bad) => s.t === bad?.t || (s.kind !== 'iter' && s.kind !== 'post'),
    which: 'the steps before it of its thread and of the host',
  });
}

function main() {
  const opts = parse(process.argv.slice(2));
  fs.mkdirSync(opts.out, { recursive: true });
  const recorded = record(opts, [opts.program], 'ARMUSER_SCHED_TRACE');
  let ok = recorded.ok, checked = 0;
  for (const [name, file, max, cutOk] of recorded.files) {
    if (!fs.existsSync(file)) {
      console.log(`${name}: no file of events`);
      ok = false;
      continue;
    }
    const runs = readRuns(file);
    let withWorkers = 0;
    runs.forEach((run, k) => {
      const o = check(opts, `${name}.${k}`, run, max, cutOk);
      if (o === null) return;
      withWorkers++;
      console.log(o.text);
      ok &&= o.ok;
    });
    if (withWorkers === 0) {
      console.log(`${name}: no run with workers in ${file}`);
      ok = false;
    }
    checked += withWorkers;
  }
  if (checked === 0) {
    console.log('no trace checked');
    ok = false;
  }
  process.exit(ok ? 0 : 1);
}

main();
