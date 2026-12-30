import { readFileSync } from 'node:fs';
import { basename, join } from 'node:path';
import { expect } from 'vitest';
import { start } from '@armuser/linux';
import { MemoryFs, memoryHost } from '@armuser/linux/host-memory';
import { jitBuilt } from '../../../../tests/support/jit.ts';
import { jitTest as test } from './fixtures.ts';

for (const name of ['SIGNAL', 'KUSER', 'RELOCATE', 'EXCLUSIVE']) {
  test(`compiled ARM Linux guest ${name}`, async ({ compiledLinux }) => {
    using session = await start({ ...compiledLinux.jit, elf: readFileSync(jitBuilt(name)), argv: ['guest'],
      host: memoryHost(), memoryBytes: 64 << 20, jit: { threshold: 0 } });
    const outcome = session.step(200_000_000);
    expect(session.jitStats().insns).toBeGreaterThan(0);
    if (name === 'SIGNAL') expect(outcome).toMatchObject({ kind: 'signal', signal: 'SIGSEGV' });
    else expect(outcome).toEqual({ kind: 'exit', code: 0 });
  });
}

function recordings(dir: string, names: string[], dynamic: boolean): void {
  for (const name of names) for (const threshold of [undefined, 0, 30000]) {
    test(`ARM Linux recording ${name} at ${threshold ?? 'interpreter'}`, async ({ compiledLinux }) => {
      const file = join(dir, name);
      const fs = new MemoryFs();
      const objects = dynamic ? readFileSync(file + '.objects', 'utf8') : '';
      if (dynamic) {
        fs.add('/lib', 'dir');
        fs.add('/lib/arm-linux-gnueabihf', 'dir');
        for (const path of objects.trimEnd().split('\n')) {
          fs.add(path, 'file', { mode: 0o755, bytes: readFileSync(join(dir, 'lib', basename(path))) });
        }
      }
      const stdout: Buffer[] = [], stderr: Buffer[] = [];
      const host = memoryHost({ fs, stdout: bytes => stdout.push(Buffer.from(bytes)), stderr: bytes => stderr.push(Buffer.from(bytes)) });
      using session = await start({ ...compiledLinux.jit, host, memoryBytes: 64 << 20, elf: readFileSync(file),
        argv: dynamic ? ['./' + name] : ['guest', 'one', 'two'],
        env: dynamic ? ['LC_ALL=C', 'LD_LIBRARY_PATH=/lib/arm-linux-gnueabihf'] : ['A32_TEST=yes'],
        jit: threshold === undefined ? undefined : { threshold } });
      const code = dynamic ? Number(readFileSync(file + '.status', 'utf8')) : 0;
      expect(session.step(200_000_000)).toEqual({ kind: 'exit', code });
      expect(Buffer.concat(stderr).toString()).toBe(objects);
      let expected = readFileSync(file + '.stdout');
      if (name === 'auxv') {
        // The last line reports the capability bits of the recording CPU.
        const hardware = Buffer.from('AT_HWCAP=01f7b0d6 AT_HWCAP2=0000005f\n');
        expect(expected.subarray(-hardware.length)).toEqual(hardware);
        expected = Buffer.concat([expected.subarray(0, -hardware.length), Buffer.from('AT_HWCAP=01c7b0d6 AT_HWCAP2=0000001f\n')]);
      }
      expect(Buffer.concat(stdout)).toEqual(expected);
    });
  }
}

const { ARMUSER_A32_GUESTS: fixed, ARMUSER_A32_DYN_GUESTS: dynamic } = process.env;
if (fixed) recordings(fixed, ['hello-arm', 'hello-thumb', 'work-arm', 'work-thumb'], false);
if (dynamic) recordings(dynamic, ['hello', 'unwind', 'math', 'lookup', 'auxv', 'thread', 'contention'], true);
