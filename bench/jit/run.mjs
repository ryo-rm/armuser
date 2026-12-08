// Run a flat AArch64 guest (build/jit/*.bin, linked at 0x10000) on a core (wasm32, or wasm64 with --module) and time it.
// Usage: node bench/jit/run.mjs NAME [--reps N] [--count] [--module PATH] [--pagemap] [--jit THRESHOLD] [--stats] [--slice BUDGET]
//   The guest memory is one direct region [CODE, STACK + STACK_SIZE) unless --pagemap maps three regions of the page map.
//   --slice runs in budgets of BUDGET instructions, as the Linux layer does. --jit turns the compiler of a module built with it on (crates/core/src/jit/, EngineOptions.jit); --stats prints its counters (Engine.jitStats).
//   Each rep makes a fresh engine, so the decode cost is in the wall time. --count adds one exact run (ARMU_RUN_EXACT, budget 2^24 per run)
//   that sums the instructions executed; its wall time is reported separately and is not the interpreter's normal speed.
import { readFileSync } from 'node:fs';
import { loadCore } from '../../packages/core/dist/core.js';

const argv = process.argv.slice(2);
const name = argv[0];
const opt = (k, d) => { const i = argv.indexOf(k); return i < 0 ? d : argv[i + 1]; };
const reps = Number(opt('--reps', 3));
const count = argv.includes('--count');
const root = new URL('../../', import.meta.url).pathname;
const code = readFileSync(`${root}build/jit/${name}.bin`);
const core = await loadCore({ module: readFileSync(opt('--module', `${root}packages/core/dist/armuser_core.wasm`)) });

const CODE = 0x10000n, DATA = 0x400000n, DATA_SIZE = 0x1000000n, STACK = 0x17f0000n, STACK_SIZE = 0x10000n;
const pagemap = argv.includes('--pagemap'), jit = opt('--jit', null), stats = argv.includes('--stats'), slice = Number(opt('--slice', 0));
function setup() {
  const e = core.newEngine(jit === null ? {} : { jit: { threshold: Number(jit) } });
  if (pagemap) {
    e.map(CODE, BigInt(Math.ceil(code.length / 4096) * 4096), { read: true, execute: true });
    e.map(DATA, DATA_SIZE, { read: true, write: true });
    e.map(STACK, STACK_SIZE, { read: true, write: true });
  } else e.mapDirect(CODE, STACK + STACK_SIZE - CODE, { read: true, write: true, execute: true });
  e.write(CODE, code);
  const cpu = e.newCpu();
  cpu.state.pc = CODE;
  return { e, cpu };
}
function finish(cpu, ev) {
  if (ev.kind !== 'fault' || ev.fault !== 'brk') throw new Error('guest did not end at brk: ' + JSON.stringify(ev, (_, v) => typeof v === 'bigint' ? v.toString() : v));
  return cpu.state.x(0);
}
// The counters of the engine's compiled code (armu_jit_stats, include/armuser/jit.h).
const jitStats = (e) => e.jitStats();
const out = { name, pagemap, jit, slice, runs: [] };
for (let r = 0; r < reps; r++) {
  const { e, cpu } = setup();
  const t0 = process.hrtime.bigint();
  let ev;
  do ev = slice ? cpu.run({ budget: slice }) : cpu.run();
  while (slice && ev.kind === 'yield' && ev.reason === 'budget');
  const ns = Number(process.hrtime.bigint() - t0);
  out.runs.push({ ns, checksum: finish(cpu, ev).toString(), ...(stats ? { jit: jitStats(e) } : {}) });
  e.free();
}
if (count) {
  // Exact slices of 2^24 instructions. Before each slice the state and the data and stack memory are saved; the slice that ends at brk instead of a yield is
  // restored and bisected on the budget (a run of budget b yields iff the slice has at least b+1 instructions, i.e. brk comes after more than b of them).
  const { e, cpu } = setup();
  const SLICE = 1 << 24;
  const snap = () => ({ st: cpu.state.save(), data: e.read(DATA, Number(DATA_SIZE)), stack: e.read(STACK, Number(STACK_SIZE)) });
  const restore = (s) => { cpu.state.restore(s.st); e.write(DATA, s.data); e.write(STACK, s.stack); };
  let n = 0, ev, s;
  let wall = 0;
  for (;;) {
    s = snap();
    const t1 = process.hrtime.bigint();
    ev = cpu.run({ budget: SLICE, exact: true });
    wall += Number(process.hrtime.bigint() - t1);
    if (ev.kind === 'yield' && ev.reason === 'budget') { n += SLICE; continue; }
    break;
  }
  const cs = finish(cpu, ev).toString();
  let lo = 0, hi = SLICE; // instructions of the last slice, brk excluded: lo yields with budget lo, hi does not
  while (hi - lo > 1) {
    const mid = (lo + hi) >> 1;
    restore(s);
    const r = cpu.run({ budget: mid, exact: true });
    if (r.kind === 'yield') lo = mid; else hi = mid;
  }
  // lo is the largest budget that yields: the slice has exactly lo instructions before brk (re-checked below)
  restore(s);
  const r1 = lo === 0 ? null : cpu.run({ budget: lo, exact: true });
  const tail = lo === 0 ? 0 : r1.kind === 'yield' ? lo : -1;
  out.insns = n + tail;
  out.exactNs = wall;
  out.exactChecksum = cs;
  e.free();
}
console.log(JSON.stringify(out));
