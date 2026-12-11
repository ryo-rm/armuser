// tlc_trace.ts : what the checks of recorded runs against a TLA+ model share (tools/jit_trace.ts, tools/sched_trace.ts): their options, the run of a
// test case that records its events to a file, and the run of TLC on one trace with the outcome it reports.
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';

export type Opts = { java: string; jar: string; model: string; out: string; max: number; program: string; cases: string[]; traces: string[]; env: string[] };

export function parse(argv: string[]): Opts {
  const o: Opts = { java: 'java', jar: '', model: '', out: '', max: 6000, program: '', cases: [], traces: [], env: [] };
  for (let i = 0; i < argv.length; i += 2) {
    const v = argv[i + 1];
    if (v === undefined) throw new Error(`${argv[i]} needs a value`);
    switch (argv[i]) {
      case '--java': o.java = v; break;
      case '--jar': o.jar = v; break;
      case '--model': o.model = v; break;
      case '--out': o.out = v; break;
      case '--max': o.max = Number(v); break;
      case '--program': o.program = v; break;
      case '--case': o.cases.push(v); break;
      case '--trace': o.traces.push(v); break;
      case '--env': o.env.push(v); break;
      default: throw new Error(`unknown option ${argv[i]}`);
    }
  }
  if (!o.jar || !o.model || !o.out || !(o.max > 0)) throw new Error('--jar, --model and --out are needed, and --max a positive number');
  return { ...o, jar: path.resolve(o.jar), model: path.resolve(o.model), out: path.resolve(o.out) };
}

// Runs each test case of --case NAME[@N] in a process of its own (command, then the doctest options), with the variable `variable` naming the file
// DIR/NAME.bin it writes its events to; the case must pass. The files of the cases that passed, with their N or --max and whether N was given
// (a trace that may be cut), after those of --trace.
export function record(opts: Opts, command: string[], variable: string): { ok: boolean; files: [string, string, number, boolean][] } {
  const files: [string, string, number, boolean][] = opts.traces.map((f) => [path.basename(f, '.bin'), f, opts.max, false]);
  let ok = true;
  for (const spec of opts.cases) {
    const [name, max] = spec.split('@');
    const file = path.join(opts.out, `${name}.bin`);
    fs.rmSync(file, { force: true });
    const env = { ...process.env, [variable]: file, ...Object.fromEntries(opts.env.map((x) => x.split(/=(.*)/s).slice(0, 2))) };
    const [cmd, ...args] = command;
    const r = spawnSync(cmd, [...args, '--no-colors', `--test-case=${name}`], { env, encoding: 'utf8', maxBuffer: 1 << 28 });
    if (r.status !== 0 || !/test cases: +1 \| +1 passed/.test(r.stdout)) {
      console.log(`${name}: the run failed or ran no test case (status ${r.status})\n${r.stdout.slice(-3000)}${r.stderr.slice(-3000)}`);
      ok = false;
      continue;
    }
    files.push([name, file, max === undefined ? opts.max : Number(max), max !== undefined]);
  }
  return { ok, files };
}

// TLC on SPEC.tla with SPEC.cfg in dir, with the heap stated rather than a share of the machine's memory. ok when the trace is followed to its end
// (TraceNotDone violated); when it is not, the text says how many steps the model follows (the last `matched` that Reached printed) and what steps
// says of the step after them and the steps near it before.
export function tlc<S>(opts: Opts, dir: string, spec: string, heap: string, head: (secs: string) => string, steps: Steps<S>): { ok: boolean; text: string } {
  const tmp = path.join(dir, 'tmp');
  fs.mkdirSync(tmp, { recursive: true });
  const t0 = Date.now();
  const run = spawnSync(opts.java, [heap, '-XX:+UseParallelGC', `-Djava.io.tmpdir=${tmp}`, '-cp', opts.jar, 'tlc2.TLC', '-workers', '1', '-cleanup',
    '-metadir', path.join(dir, 'meta'), '-config', `${spec}.cfg`, `${spec}.tla`], { cwd: dir, encoding: 'utf8', maxBuffer: 1 << 30 });
  const h = head(((Date.now() - t0) / 1000).toFixed(1));
  const out = `${run.stdout}${run.stderr}`;
  const log = path.join(dir, 'tlc.log');
  fs.writeFileSync(log, out);
  if (/Error: Invariant TraceNotDone is violated/.test(out)) return { ok: true, text: `${h}: the model follows the trace` };
  const viol = out.match(/Error: Invariant (\w+) is violated/);
  if (viol) return { ok: false, text: `${h}: a state of the trace violates ${viol[1]} (${log})` };
  if (!/Model checking completed\. No error has been found\./.test(out)) return { ok: false, text: `${h}: TLC did not finish (${log})\n${out.slice(-2000)}` };
  const matched = [...out.matchAll(/<<"matched", (\d+)>>/g)].map((m) => Number(m[1])).pop() ?? 0;
  const bad = steps.list[matched];
  const before = steps.list.slice(0, matched).filter((s) => steps.near(s, bad)).slice(-12);
  return {
    ok: false,
    text: `${h}: the model follows ${matched} steps; no behaviour takes step ${matched + 1}:\n${bad ? steps.show(bad) : '  (none)'}\n  ${steps.which}:\n${before.map(steps.show).join('\n')}`,
  };
}
// The steps of a trace, for the report of one the model does not follow: how a step is shown, which steps before it are shown, and what they are.
export type Steps<S> = { list: S[]; show: (s: S) => string; near: (s: S, bad: S | undefined) => boolean; which: string };
