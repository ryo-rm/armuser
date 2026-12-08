// The comparisons of the forms of forms_fp.test.ts and of an integer loop in workerd, which relaxed.test.ts and workerd.test.ts run with `workerd test` after
// tests/support/workerd.ts strips the types of this file and of the two it imports and writes an entry that imports the modules: the interpreter of the
// installer alone built without wasm-float (workerd refuses the loader of a module with the compiler) against the installer alone built with wasm-float
// (and with wasm-relaxed-simd, for `relaxed`), running the pages recorded on Node. workerd compiles no module at run time, so the entry imports every module
// compiled already. A difference, a run without installed code or, for `relaxed`, an engine whose check did not pass throws; else the report.
import { loadCore, type Core, type Engine, type EngineOptions } from '@armuser/core';
import { FORMS, OREC, REC, code, runs } from './fp_records.ts';
import { INTEGER_RECORD, firstDiff, integerInput, integerLoop, runLoop } from './loop.ts';

// A view of core whose engines install the bundles and add the matches of their installed code to `matched` as each is freed.
function installing(core: Core, aot: WebAssembly.Module[], matched: { n: number }): Core {
  return Object.create(core, {
    newEngine: {
      value: (o: EngineOptions = {}): Engine => {
        const e = core.newEngine({ ...o, aot });
        const free = e.free.bind(e);
        e.free = (): void => {
          matched.n += e.jitStats().aotMatches;
          free();
        };
        return e;
      },
    },
  }) as Core;
}

/** The forms named, each on its directed records and `random` random ones, with the interpreter of `oracleModule` against the installed bundles on `aotModule`, which has relaxed SIMD when `relaxed`. */
export async function compare(oracleModule: WebAssembly.Module, aotModule: WebAssembly.Module, bundles: WebAssembly.Module[], forms: string[], random: number, relaxed: boolean):
  Promise<{ fused: boolean; lanes: Record<string, number> }> {
  const oracle = await loadCore({ module: oracleModule });
  const aot = await loadCore({ module: aotModule });
  const probe = aot.newEngine();
  const fused = (probe.aotHeader().features & (1n << 63n)) !== 0n;
  probe.free();
  if (relaxed && !fused) throw new Error('the check of relaxed SIMD did not pass in workerd');
  const lanes: Record<string, number> = {};
  for (const name of forms) {
    const f = FORMS[name];
    lanes[name] = 0;
    for (const [input, idx, alias] of runs(name, random)) {
      const n = input.length / REC, matched = { n: 0 };
      const want = runLoop(oracle, code(f, idx, alias), input, n, n * OREC);
      const got = runLoop(installing(aot, bundles, matched), code(f, idx, alias), input, n, n * OREC);
      if (matched.n === 0) throw new Error(`${name}: no installed code ran (element ${idx}, aliasing ${alias})`);
      const at = firstDiff(got.out, want.out, OREC);
      if (at !== -1 || !got.state.equals(want.state)) throw new Error(`${name}: record ${at} or the cpu state differs (element ${idx}, aliasing ${alias})`);
      lanes[name] += n * 2 * (f[1] ? 4 : 2);
    }
  }
  return { fused, lanes };
}

/** The integer loop of loop.ts over `n` records: the interpreter of `oracleModule` against the installed bundles on `aotModule`; the number of records. */
export async function integer(oracleModule: WebAssembly.Module, aotModule: WebAssembly.Module, bundles: WebAssembly.Module[], n: number): Promise<number> {
  const oracle = await loadCore({ module: oracleModule });
  const aot = await loadCore({ module: aotModule });
  const matched = { n: 0 };
  const want = runLoop(oracle, integerLoop(), integerInput(n), n, n * INTEGER_RECORD);
  const got = runLoop(installing(aot, bundles, matched), integerLoop(), integerInput(n), n, n * INTEGER_RECORD);
  if (matched.n === 0) throw new Error('integer loop: no installed code ran');
  const at = firstDiff(got.out, want.out, INTEGER_RECORD);
  if (at !== -1 || !got.state.equals(want.state)) throw new Error(`integer loop: record ${at} or the cpu state differs`);
  return n;
}
