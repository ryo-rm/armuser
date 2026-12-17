// Preload: runs the Linux layer with exact_budget = 1 and sums armu_linux_charged over every step; appends {charged, steps} to $ARMU_COUNT at exit.
// The sum is an upper bound of the instructions executed: each system call, fault or waiting turn adds 1024, and a stretch ended by one is charged whole.
import fs from 'node:fs';
const out = process.env.ARMU_COUNT;
let charged = 0n, steps = 0;
const orig = WebAssembly.instantiate;
WebAssembly.instantiate = async function (...args) {
  const r = await orig.apply(this, args);
  const inst = r instanceof WebAssembly.Instance ? r : r.instance;
  const x = inst.exports;
  if (typeof x.armu_wasm_linux_step !== 'function') return r;
  const w = {};
  for (const k of Object.keys(x)) w[k] = x[k];
  w.armu_wasm_linux_new = (a, b, c, d, ...rest) => x.armu_wasm_linux_new(a, b, c, 1, ...rest);
  w.armu_wasm_linux_step = (p, b, o) => { const v = x.armu_wasm_linux_step(p, b, o); charged += BigInt(x.armu_wasm_linux_charged(p)); steps++; return v; };
  const fake = Object.create(WebAssembly.Instance.prototype, { exports: { value: w } });
  return r instanceof WebAssembly.Instance ? fake : { module: r.module, instance: fake };
};
process.on('exit', () => fs.appendFileSync(out, JSON.stringify({ charged: String(charged), steps }) + '\n'));
