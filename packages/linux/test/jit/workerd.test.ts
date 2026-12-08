// The modules shipped with compiled code, built with wasm-float, in workerd (linux_worker.ts), which compiles no module at run time: the pages that a guest of
// tests/e2e/guest/jit_spawn.c compiled on Node with armuser_linux_jit, packed and installed on armuser_linux_aot, whose output and outcome are those of the
// interpreter, and whose counters show that installed pages matched and that nothing was compiled there. Run with JIT_FLOAT only.
import fs from 'node:fs';
import path from 'node:path';
import { expect, test } from 'vitest';
import { packAot, type AotPage } from '@armuser/core';
import { drive, fingerprint, start } from '@armuser/linux';
import { MemoryFs, memoryHost } from '@armuser/linux/host-memory';
import { jitBuilt, jitKind } from '../../../../tests/support/jit.ts';
import { WorkerdPackage } from '../../../../tests/support/workerd.ts';

const MODE = 'two';
const files = { jit: jitBuilt(jitKind('armuser_linux_jit.wasm')), aot: jitBuilt(jitKind('armuser_linux_aot.wasm')), oracle: jitBuilt('armuser_linux_aot.wasm'), guest: jitBuilt('jit_spawn') };

test('in workerd, the pages a guest compiled on Node run from the installed bundle and print what the interpreter prints', async () => {
  const elf = new Uint8Array(fs.readFileSync(files.guest));
  const jit = new Uint8Array(fs.readFileSync(files.jit));
  const m = new MemoryFs();
  m.add('/app', 'dir', { mode: 0o755 });
  m.add('/app/g', 'file', { mode: 0o755, bytes: elf });
  const recorded: AotPage[] = [], out: string[] = [];
  const s = await start({ module: jit, fingerprint: await fingerprint(jit), elf, argv: ['/app/g', MODE], memoryBytes: 64 << 20, jit: { threshold: 0 }, aotRecord: (p) => void recorded.push(p),
    host: memoryHost({ fs: m, stdin: new Uint8Array(), stdout: (b) => out.push(new TextDecoder().decode(b)), stderr: () => {} }) });
  await drive(s);
  s.free();
  expect(recorded.length, 'pages were recorded').toBeGreaterThan(0);
  expect(out.join(''), 'the output of the guest').toMatch(/^loop = 0x[0-9a-f]+\nloop = 0x[0-9a-f]+\ndone\n$/);
  const bundles = packAot(recorded, { maxPages: 2 });

  const dist = path.dirname(new URL(import.meta.resolve('@armuser/linux')).pathname);
  const core = path.dirname(new URL(import.meta.resolve('@armuser/core')).pathname);
  const here = path.dirname(new URL(import.meta.url).pathname);
  const w = new WorkerdPackage();
  try {
    w.source(path.join(here, 'linux_worker.ts'), 'linux_worker.js');
    w.dist(core, 'core', ['core.js', 'cpu_state.js', 'module_version.js']);
    w.dist(dist, 'linux', ['armuser.js', 'host-memory/host.js']);
    w.module('oracle', files.oracle);
    w.module('aot', files.aot);
    w.data('guest.bin', elf);
    bundles.forEach((b, i) => w.module(`bundle${i}`, b));
    const prints = [files.oracle, files.aot].map((f) => fingerprint(new Uint8Array(fs.readFileSync(f))));
    w.entry("import { compare } from './linux_worker.js';\nimport guest from './guest.bin';",
      `return compare(oracle, ${JSON.stringify(await prints[0])}, aot, ${JSON.stringify(await prints[1])}, [${bundles.map((_, i) => `bundle${i}`).join(', ')}], new Uint8Array(guest), ${JSON.stringify(MODE)});`);
    const report = w.run() as { want: { out: string }; got: { out: string; matched: number; compiled: number } };
    expect(report.got.out, 'the output in workerd').toBe(out.join(''));
    expect(report.got.matched, 'installed pages matched').toBeGreaterThan(0);
    expect(report.got.compiled, 'nothing compiled in workerd').toBe(0);
  } finally {
    w.remove();
  }
});
