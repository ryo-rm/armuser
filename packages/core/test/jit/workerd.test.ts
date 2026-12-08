// The modules shipped with compiled code, built with wasm-float, in workerd (fp_worker.ts), which compiles no module at run time: pages recorded on Node by
// armuser_core_jit for every form of forms_fp.test.ts and for an integer loop, packed and installed on armuser_core_aot, whose results are those of the interpreter
// of the module built without wasm-float, the integer kernels. Run with JIT_FLOAT only (the relaxed build has its own test, relaxed.test.ts).
import { expect, test } from 'vitest';
import { packAot, type AotPage } from '@armuser/core';
import { core, expectFloatPages, runLoop } from './driver.ts';
import { FORMS, REC, code } from './fp_records.ts';
import { inWorkerd } from './fp_workerd.ts';
import { INTEGER_RECORD, integerInput, integerLoop } from './loop.ts';
import { jitBuilt } from '../../../../tests/support/jit.ts';

// The random records of a form, as relaxed.test.ts: 2^19 beside the directed ones. The integer loop runs over 2^16 records.
const RANDOM = 1 << 19;
const INTEGER = 1 << 16;

test('in workerd, the pages recorded by the shipped module compute the results of the interpreter without wasm-float', async () => {
  const rec: AotPage[] = [];
  const c = await core(0, rec);
  const forms = Object.keys(FORMS);
  for (const name of forms) for (let idx = 0; idx < (FORMS[name][2] ? 4 : 1); idx++) for (let alias = 0; alias < 3; alias++) runLoop(c, code(FORMS[name], idx, alias), Buffer.alloc(16 * REC), 16, 16 * 48);
  runLoop(c, integerLoop(), integerInput(INTEGER), INTEGER, INTEGER * INTEGER_RECORD);
  expectFloatPages(rec, true);
  const bundles = packAot(rec, { maxPages: 16 });
  const report = inWorkerd(jitBuilt('armuser_core_aot_float.wasm'), bundles,
    `return { forms: await compare(oracle, aot, bundles, ${JSON.stringify(forms)}, ${RANDOM}, false), integer: await integer(oracle, aot, bundles, ${INTEGER}) };`) as
    { forms: { lanes: Record<string, number> }; integer: number };
  expect(Object.keys(report.forms.lanes)).toEqual(forms);
  for (const n of forms) expect(report.forms.lanes[n], n).toBeGreaterThanOrEqual(2e6);
  expect(report.integer).toBe(INTEGER);
});
