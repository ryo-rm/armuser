// A guest of tests/e2e/guest/jit_spawn.c in workerd, which tests/support/workerd.ts runs with `workerd test` (workerd.test.ts): once on the interpreter of the
// Linux module with the installer alone built without wasm-float, once on the module built with wasm-float with the bundles recorded on Node installed. workerd compiles
// no module at run time, so the entry imports both modules and the bundles compiled already. A difference of the output or the outcome, installed code that did not
// run or a page compiled in workerd throws; else the report.
import { drive, start, type Outcome } from '@armuser/linux';
import { MemoryFs, memoryHost } from '@armuser/linux/host-memory';

type Ran = { outcome: Outcome; out: string; matched: number; compiled: number; mismatched: number };

async function ran(module: WebAssembly.Module, fingerprint: string, elf: Uint8Array, mode: string, aot?: WebAssembly.Module[]): Promise<Ran> {
  const fs = new MemoryFs();
  fs.add('/app', 'dir', { mode: 0o755 });
  fs.add('/app/g', 'file', { mode: 0o755, bytes: elf });
  const out: string[] = [];
  const host = memoryHost({ fs, stdin: new Uint8Array(), stdout: (b) => out.push(new TextDecoder().decode(b)), stderr: () => {} });
  const session = await start({ module, fingerprint, elf, argv: ['/app/g', mode], host, memoryBytes: 64 << 20, ...(aot ? { aot } : {}) });
  try {
    const outcome = await drive(session);
    const stats = session.jitStats();
    return { outcome, out: out.join(''), matched: stats.aotMatches, compiled: stats.pagesCompiled, mismatched: stats.aotMismatches };
  } finally {
    session.free();
  }
}

/** The guest `elf` in `mode` on the interpreter of `oracle` and on `aot` with `bundles` installed; the two runs. */
export async function compare(oracle: WebAssembly.Module, oracleFingerprint: string, aot: WebAssembly.Module, aotFingerprint: string, bundles: WebAssembly.Module[], elf: Uint8Array, mode: string):
  Promise<{ want: Ran; got: Ran }> {
  const want = await ran(oracle, oracleFingerprint, elf, mode);
  const got = await ran(aot, aotFingerprint, elf, mode, bundles);
  if (JSON.stringify([got.outcome, got.out]) !== JSON.stringify([want.outcome, want.out])) throw new Error(`the installed run differs: ${JSON.stringify(got)} against ${JSON.stringify(want)}`);
  if (want.matched !== 0 || want.compiled !== 0) throw new Error('the interpreter ran compiled code');
  if (got.matched === 0) throw new Error('no installed code ran');
  if (got.compiled !== 0 || got.mismatched !== 0) throw new Error(`pages were compiled or refused in workerd: ${JSON.stringify(got)}`);
  return { want, got };
}
