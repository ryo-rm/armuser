// The vector FP forms the compiler completes inline under its FP guard (jit/fp.rs, vfp): FMLA, FMLS and FMUL by vector and by element, FADD
// and FSUB, single precision, 2 and 4 lanes. Each record sets FPCR and FPSR, runs the form twice (two operand sets; the second sometimes
// with Vd aliasing Vn or Vm) and stores both results and FPSR. Every way writes the records and the final cpu state of the interpreter
// (the integer kernels; with JIT_FLOAT, those of the module built without wasm-float, driver.ts). The pages compiled have no floating-point
// instruction without wasm-float (driver.ts, expectFloatPages). Each form gets directed records (edge values in lane 0 with ordinary other
// lanes, and in every lane) and random ones: operands near one, cancelling sums, and FMLA sums at a midpoint of two singles once rounded to
// a double (fp_records.ts). With JIT_RELAXED the pages of FMLA and FMLS have relaxed SIMD, and those of the other forms none (expectRelaxedPages).
import { beforeAll, expect, test } from 'vitest';
import { SOAK, WAYS, Ways, expectFloatPages, expectRelaxedPages, firstDiff, runLoop } from './driver.ts';
import { FORMS, OREC, REC, code, runs } from './fp_records.ts';

const RANDOM = 32 * 65536 * SOAK;

let ways: Ways;
beforeAll(async () => { ways = await Ways.create(); });

test.each(Object.keys(FORMS))('%s', async (name) => {
  const f = FORMS[name];
  for (const [input, idx, alias] of runs(name, RANDOM)) {
    const n = input.length / REC;
    const r = await ways.run((core) => runLoop(core, code(f, idx, alias), input, n, n * OREC));
    expect(r.interp.stats.compiled, 'the oracle way interpreted').toBe(0);
    expect(r.jit0.stats.compiled, 'the compiler compiled the loop').toBeGreaterThan(0);
    expect(r.jit0.stats.refused).toBe(0);
    expect(r.aot.stats.aotMatched, 'the installed compiled page ran').toBeGreaterThan(0);
    expectFloatPages(ways.recorded, true);
    expectRelaxedPages(ways.recorded, f[3] === 'fma' || f[3] === 'fms');
    for (const way of WAYS) {
      expect(firstDiff(r[way].result.out, r.interp.result.out, OREC), `${way}: the first record that differs (element ${idx}, aliasing ${alias})`).toBe(-1);
      expect(r[way].result.state.equals(r.interp.result.state), `${way}: the cpu state`).toBe(true);
    }
  }
});
