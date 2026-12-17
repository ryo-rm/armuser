// A core file (Session.writeCore) of a run with compiled code is the core file of the same run without it: the guest compiles its loop at the first
// entry and then faults (tests/e2e/guest/jit_spawn.c, "fault"), and the two files, registers, notes and memory, are equal byte for byte.
import fs from 'node:fs';
import { expect } from 'vitest';
import { run, type CompiledCodeOptions } from '@armuser/linux';
import { MemoryFs, memoryHost } from '@armuser/linux/host-memory';
import { linuxModuleTest as base } from '../../../../tests/support/fixtures.ts';
import { jitBuilt, jitKind } from '../../../../tests/support/jit.ts';

const test = base
  .override('modulePath', { scope: 'worker' }, () => jitBuilt(jitKind('armuser_linux_jit.wasm')))
  .extend('elf', { scope: 'worker' }, () => fs.readFileSync(jitBuilt('jit_spawn')));

// The core of the run, with a host whose randomness and clock are the same in every run: AT_RANDOM is in the auxiliary vector and on the stack.
async function coreOf(linux: { module: WebAssembly.Module; fingerprint: string }, elf: Uint8Array, code: CompiledCodeOptions): Promise<{ core: Uint8Array; compiled: number }> {
  const files = new MemoryFs();
  files.add('/app', 'dir', { mode: 0o755 });
  files.add('/app/g', 'file', { mode: 0o755, bytes: elf });
  const host = memoryHost({ fs: files, random: (bytes) => bytes.fill(0x5a) });
  let core = new Uint8Array(), compiled = 0;
  const r = await run({
    ...linux, elf, argv: ['/app/g', 'fault'], host, ...code,
    ended: (session, result) => {
      compiled = session.jitStats().pagesCompiled;
      if (result.kind !== 'signal') return;
      const pieces: [bigint, Uint8Array][] = [];
      core = new Uint8Array(Number(session.writeCore(result.pid, (offset, bytes) => void pieces.push([offset, bytes]))));
      for (const [offset, bytes] of pieces) core.set(bytes, Number(offset));
    },
  });
  expect(r).toMatchObject({ kind: 'signal', signal: 'SIGSEGV' });
  return { core, compiled };
}

test('the core file of a run with compiled code equals that of the interpreter', async ({ loaded: linux, elf }) => {
  const interpreted = await coreOf(linux, elf, {});
  const jit = await coreOf(linux, elf, { jit: { threshold: 0 } });
  expect(interpreted.compiled).toBe(0);
  expect(jit.compiled).toBeGreaterThan(0);
  expect(jit.core.length).toBe(interpreted.core.length);
  expect(Buffer.compare(jit.core, interpreted.core)).toBe(0);
});
