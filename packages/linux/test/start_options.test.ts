// What start takes and refuses: strings with a NUL, the memory of a process, the functions of the host table and a host that fails while the program is
// loaded. The guests are assembled in step_guests.ts and run on the module the package ships, on each of the two hosts.
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterEach, beforeAll, beforeEach, describe, expect, test } from 'vitest';
import { run, start, type Host, type RunOptions } from '@armuser/linux';
import { HOST_KINDS, failing, hostFactory } from '../../../tests/support/hosts.ts';
import { EXIT_ZERO, FORKED_CAT, LINK, elfWithInterpreter, sleeper, stepPastYields } from './step_guests.ts';
import { shippedModule } from './module.ts';

let module: WebAssembly.Module;
beforeAll(async () => { module = await shippedModule(); });

// The host with the functions of the table that the test names taken away: a host object is the table.
const without = <H extends Host>(host: H, ...names: string[]): H => new Proxy(host, { get: (target, name) => (names.includes(name as string) ? undefined : Reflect.get(target, name)) });

describe.each(HOST_KINDS)('on the %s host', (kind) => {
  let root: string;
  beforeEach(() => { root = fs.mkdtempSync(path.join(os.tmpdir(), 'armuser-start-')); });
  afterEach(() => fs.rmSync(root, { recursive: true, force: true }));
  const hosts = (...args: Parameters<ReturnType<typeof hostFactory>>) => hostFactory(kind, root)(...args);
  const options = (elf: Uint8Array, host: RunOptions['host'] = hosts(), more: Partial<RunOptions> = {}): RunOptions => ({ module, elf, argv: ['guest'], host, ...more });

  describe('an argument or an environment string that holds a NUL', () => {
    test('is refused in argv, as it would be two strings to the guest', async () => {
      await expect(start(options(EXIT_ZERO, hosts(), { argv: ['guest', 'a\0b'] }))).rejects.toThrow(TypeError);
    });

    test('is refused in env', async () => {
      await expect(start(options(EXIT_ZERO, hosts(), { env: ['A=1\0B=2'] }))).rejects.toThrow(TypeError);
    });
  });

  // Each process has 1100 MiB: the second and the third of the three lie above 2 GiB of the memory of the module, and the guest reads and writes through a
  // buffer on its stack, at the top of its memory.
  test('a guest whose memory lies above 2 GiB of a wasm32 module reads and writes through the host', async () => {
    const out: Buffer[] = [];
    const host = hosts({ stdin: new TextEncoder().encode('high\n'), stdout: (b) => out.push(Buffer.from(b)) });
    await expect(run(options(FORKED_CAT, host, { memoryBytes: 1100 << 20 }))).resolves.toEqual({ kind: 'exit', code: 0 });
    expect(Buffer.concat(out).toString()).toBe('high\n');
  });

  // host.h says which functions a table may leave out and what the layer does without each.
  describe('a host table', () => {
    test('without required functions is refused by their names when the session is made, not at the first call that reaches them', async () => {
      await expect(start(options(EXIT_ZERO, without(hosts(), 'statfs', 'readlink')))).rejects.toThrow(expect.objectContaining({ name: 'TypeError', message: expect.stringMatching(/readlink, statfs/) }));
    });

    test('without sleep, poll and link runs a guest that needs none', async () => {
      await expect(run(options(EXIT_ZERO, without(hosts(), 'sleep', 'poll', 'link')))).resolves.toEqual({ kind: 'exit', code: 0 });
    });

    test('without sleep does not sleep: a guest that sleeps waits for the embedder', async () => {
      const session = await start(options(sleeper(3600), without(hosts(), 'sleep')));
      try {
        expect(stepPastYields(session)).toEqual({ kind: 'wait', timeoutNs: expect.any(Number) });
      } finally {
        session.free();
      }
    });

    test('without link stops by name the run of a guest that links a file', async () => {
      await expect(run(options(LINK, without(hosts(), 'link')))).resolves.toMatchObject({ kind: 'stop', message: expect.stringMatching(/unimplemented link/) });
    });
  });

  describe('a failure of the host while the program is loaded', () => {
    const failed = () => ({ ...hosts(), stat: failing(kind, 'EWHATEVER', 'stat'), open: failing(kind, 'EWHATEVER', 'open'), fstat: failing(kind, 'EWHATEVER', 'fstat') }) as unknown as RunOptions['host'];
    const refusal = expect.objectContaining({ code: 'ERR_ARMUSER_HOST', message: expect.stringMatching(/EWHATEVER/) });

    test('rejects run with the code of the host, never a stop', async () => {
      await expect(run(options(elfWithInterpreter('/lib/ld-test.so.1'), failed()))).rejects.toThrow(refusal);
    });

    test('rejects start with the code of the host', async () => {
      await expect(start(options(elfWithInterpreter('/lib/ld-test.so.1'), failed()))).rejects.toThrow(refusal);
    });
  });
});
