// The run of fp_worker.ts in workerd for relaxed.test.ts and workerd.test.ts: the worker and the files it imports, the modules of @armuser/core, the interpreter of
// the installer alone built without wasm-float as `oracle`, the installer alone in `aotFile` as `aot` and the packed bundles as `bundles`; `body` is the
// JavaScript of the async function whose result is returned (tests/support/workerd.ts).
import path from 'node:path';
import { jitBuilt } from '../../../../tests/support/jit.ts';
import { WorkerdPackage } from '../../../../tests/support/workerd.ts';

export function inWorkerd(aotFile: string, bundles: Uint8Array[], body: string): unknown {
  const here = path.dirname(new URL(import.meta.url).pathname), dist = path.dirname(new URL(import.meta.resolve('@armuser/core')).pathname);
  const w = new WorkerdPackage();
  try {
    for (const f of ['fp_worker', 'fp_records', 'loop']) w.source(path.join(here, `${f}.ts`), `${f}.js`);
    w.dist(dist, 'core', ['core.js']);
    w.module('oracle', jitBuilt('armuser_core_aot.wasm'));
    w.module('aot', aotFile);
    bundles.forEach((b, i) => w.module(`bundle${i}`, b));
    w.entry("import { compare, integer } from './fp_worker.js';", `const bundles = [${bundles.map((_, i) => `bundle${i}`).join(', ')}]; ${body}`);
    return w.run();
  } finally {
    w.remove();
  }
}
