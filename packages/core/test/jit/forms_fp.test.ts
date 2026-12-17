import { expect } from 'vitest';
import { wasmOps } from '../../../../tests/support/wasm_ops.ts';
import { coreTest as test } from '../fixtures.ts';
import { WAYS, firstDiff, runLoop } from './driver.ts';
import { FORMS, OREC, REC, code, runs } from './fp_records.ts';

test.for(Object.keys(FORMS))('%s', async (name, { ways, jit }) => {
  const randomCount = 32 * 65536 * jit.soak;
  const f = FORMS[name];
  for (const [input, idx, alias] of runs(name, randomCount)) {
    const n = input.length / REC;
    const r = await ways.run((core) => runLoop(core, code(f, idx, alias), input, n, n * OREC));
    expect(r.interp.stats.compiled, 'the oracle way interpreted').toBe(0);
    expect(r.jit0.stats.compiled, 'the compiler compiled the loop').toBeGreaterThan(0);
    expect(r.jit0.stats.refused).toBe(0);
    expect(r.aot.stats.aotMatched, 'the installed compiled page ran').toBeGreaterThan(0);
    expect(ways.recorded.length, 'pages were recorded').toBeGreaterThan(0);
    const ops = wasmOps(...ways.recorded.map(page => page.code));
    expect(ops.float).toBe(jit.float);
    expect(ops.relaxed).toEqual(jit.relaxed && f[3] === 'fma' ? [0x105] : jit.relaxed && f[3] === 'fms' ? [0x106] : []);
    for (const page of ways.recorded) expect(page.header.wasmFloat).toBe(jit.float);
    for (const way of WAYS) {
      expect(firstDiff(r[way].result.out, r.interp.result.out, OREC), `${way}: the first record that differs (element ${idx}, aliasing ${alias})`).toBe(-1);
      expect(r[way].result.state.equals(r.interp.result.state), `${way}: the cpu state`).toBe(true);
    }
  }
});
