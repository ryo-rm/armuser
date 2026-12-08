// Times the host import of compiled code (armu_jit_load, include/armuser/jit.h) of the Linux layer without changing it: the time inside the calls that
// instantiate a page's module, and how many calls were made and refused. Appends one JSON line to $ARMU_JIT_TIMES at exit.
import fs from 'node:fs';
const out = process.env.ARMU_JIT_TIMES;
const t = { loadMs: 0, calls: 0, refused: 0 };
const orig = WebAssembly.instantiate;
WebAssembly.instantiate = function (m, imp) {
  const env = imp && imp.env;
  if (env && env.armu_jit_load) {
    const load = env.armu_jit_load;
    env.armu_jit_load = (...a) => {
      const t0 = performance.now();
      const r = load(...a);
      t.loadMs += performance.now() - t0;
      t.calls++;
      if (r !== 0) t.refused++;
      return r;
    };
  }
  return orig.apply(this, arguments);
};
if (out) process.on('exit', () => fs.appendFileSync(out, JSON.stringify(t) + '\n'));
