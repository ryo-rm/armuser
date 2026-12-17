import { expect, inject, test } from 'vitest';
import { FORMS } from './fp_records.ts';
import { compare, integer } from './fp_worker.ts';

const recorded = inject('recorded');
const random = 1 << 19;

// workerd compiles no module at run time: the files are imported as compiled modules.
const load = async (file: string): Promise<WebAssembly.Module> => (await import(/* @vite-ignore */ `/@fs${file}`)).default;
const oracle = await load(recorded.oracle), aot = await load(recorded.aot);
const bundles = await Promise.all(recorded.bundles.map(load));

test.skipIf(recorded.relaxed)('in workerd, the pages recorded by the shipped module compute the results of the interpreter without wasm-float', async () => {
  expect(recorded.pages).toBeGreaterThan(0);
  expect(recorded.ops).toEqual({ float: true, relaxed: [] });
  const forms = Object.keys(FORMS);
  const report = await compare(oracle, aot, bundles, forms, random, false);
  expect(Object.keys(report.lanes)).toEqual(forms);
  for (const n of forms) expect(report.lanes[n], n).toBeGreaterThanOrEqual(2e6);
  expect(await integer(oracle, aot, bundles, 1 << 16)).toBe(1 << 16);
});

test.skipIf(!recorded.relaxed)('in workerd, the pages recorded with relaxed SIMD compute the results of the interpreter without wasm-float', async () => {
  expect(recorded.pages).toBeGreaterThan(0);
  expect(recorded.ops).toEqual({ float: true, relaxed: [0x105, 0x106] });
  const forms = Object.keys(FORMS).filter((n) => FORMS[n][3] === 'fma' || FORMS[n][3] === 'fms');
  const report = await compare(oracle, aot, bundles, forms, random, true);
  expect(report.fused).toBe(true);
  expect(Object.keys(report.lanes)).toEqual(forms);
  for (const n of forms) expect(report.lanes[n], n).toBeGreaterThanOrEqual(2e6);
});
