// What start takes and refuses: strings with a NUL, the memory of a process, the functions of the host table and a host that fails while the program is
// loaded. The guests are assembled in step_guests.ts and run on the module the package ships, on each of the two hosts.

import { describe, expect } from 'vitest';
import { linuxTest as test } from './fixtures.ts';
import { withExports } from './patched_module.ts';
import { memoryHost } from '@armuser/linux/host-memory';
import { run, start, type Host, type RunOptions } from '@armuser/linux';
import { HOST_KINDS, failing } from '../../../tests/support/hosts.ts';
import { CROSSING_CAT, EXIT_ZERO, FORKED_CAT, LINK, MEMORY_INFO, elfWithInterpreter, sleeper, stepPastYields } from './step_guests.ts';

// The host with the functions of the table that the test names taken away: a host object is the table.
const without = <H extends Host>(host: H, ...names: string[]): H => new Proxy(host, { get: (target, name) => (names.includes(name as string) ? undefined : Reflect.get(target, name)) });

test.for([0, 1024, 8 * 2 ** 30])('reportedMemoryBytes = %i changes only what the guest sees', async (reportedMemoryBytes, { module }) => {
  const chunks: Buffer[] = [], memoryBytes = 16 << 20;
  const host = memoryHost({ stdout: bytes => chunks.push(Buffer.from(bytes)) });
  using session = await start({ module, host, elf: MEMORY_INFO, argv: ['guest'], memoryBytes, reportedMemoryBytes });
  expect(session.step()).toMatchObject({ kind: 'exit', code: 0 });
  const run = session.memoryReport().run;
  expect(run.memoryBytes).toBe(memoryBytes);
  const total = reportedMemoryBytes || memoryBytes, free = Math.max(0, total - run.heldBytes);
  const out = Buffer.concat(chunks);
  expect(out.readBigUInt64LE(32)).toBe(BigInt(total));
  expect(out.readBigUInt64LE(40)).toBe(BigInt(free));
  const info = out.toString('ascii', 112);
  for (const [name, value] of Object.entries({ MemTotal: total, MemFree: free, MemAvailable: free })) {
    expect(info).toMatch(new RegExp(`^${name}:\\s+${value / 1024} kB$`, 'm'));
  }
});

test('reportedMemoryBytes rejects invalid sizes and requires module support only for an override', async ({ moduleBytes }) => {
  const module = withExports(moduleBytes, entries => entries.filter(e => e.name !== 'armu_wasm_linux_new_with_reported_memory'));
  const options = { module, host: memoryHost(), elf: EXIT_ZERO, argv: ['guest'] };
  for (const reportedMemoryBytes of [-1, 0.5, 2 ** 53]) {
    await expect(start({ ...options, reportedMemoryBytes })).rejects.toThrow(RangeError);
  }
  await expect(run({ ...options, reportedMemoryBytes: 0 })).resolves.toEqual({ kind: 'exit', code: 0 });
  await expect(start({ ...options, reportedMemoryBytes: 2 ** 30 })).rejects.toMatchObject({ code: 'ERR_ARMUSER_UNIMPL' });
});

test('monotonicPassthrough requires a boolean and module support for the opt-in', async ({ moduleBytes }) => {
  const module = withExports(moduleBytes, entries => entries.filter(e => e.name !== 'armu_wasm_linux_new_with_options'));
  const options = { module, host: memoryHost(), elf: EXIT_ZERO, argv: ['guest'] };
  await expect(start({ ...options, monotonicPassthrough: 1 as never })).rejects.toThrow(TypeError);
  await expect(run({ ...options, monotonicPassthrough: false })).resolves.toEqual({ kind: 'exit', code: 0 });
  await expect(start({ ...options, monotonicPassthrough: true })).rejects.toMatchObject({ code: 'ERR_ARMUSER_UNIMPL' });
});

test('a module without the direct mmap entry runs with the default and refuses the opt-in', async ({ moduleBytes }) => {
  const module = withExports(moduleBytes, (entries) => entries.filter((e) => e.name !== 'armu_wasm_linux_set_direct_mmap'));
  const options = { module, host: memoryHost(), elf: EXIT_ZERO, argv: ['guest'] };
  await expect(run(options)).resolves.toEqual({ kind: 'exit', code: 0 });
  await expect(start({ ...options, directMmap: true })).rejects.toMatchObject({ code: 'ERR_ARMUSER_UNIMPL' });
});

test('start and run reject a non-boolean directMmap', async ({ module }) => {
  const options = { module, host: memoryHost(), elf: EXIT_ZERO, argv: ['guest'], directMmap: 1 as unknown as boolean };
  await expect(start(options)).rejects.toThrow(TypeError);
  await expect(run(options)).rejects.toThrow(TypeError);
});

describe.each(HOST_KINDS)('on the %s host', (kind) => {
  const hostsTest = test
    .extend('hosts', ({ tempDir: root, hostsFor }) => hostsFor(kind, root))
    .extend('options', ({ hosts, module }) => (elf: Uint8Array, host: RunOptions['host'] = hosts(), more: Partial<RunOptions> = {}): RunOptions => ({ module, elf, argv: ['guest'], host, ...more }));

  describe('an argument or an environment string that holds a NUL', () => {
    hostsTest('is refused in argv, as it would be two strings to the guest', async ({ options, hosts }) => {
      await expect(start(options(EXIT_ZERO, hosts(), { argv: ['guest', 'a\0b'] }))).rejects.toThrow(TypeError);
    });

    hostsTest('is refused in env', async ({ options, hosts }) => {
      await expect(start(options(EXIT_ZERO, hosts(), { env: ['A=1\0B=2'] }))).rejects.toThrow(TypeError);
    });
  });

  hostsTest('host buffers and unaligned guest loads and stores cross backing pieces', async ({ hosts, options }) => {
    const input = Buffer.from('12345678'), out: Buffer[] = [];
    const host = hosts({ stdin: input, stdout: (bytes) => out.push(Buffer.from(bytes)) });
    await expect(run(options(CROSSING_CAT, host, { memoryBytes: 32 << 20 }))).resolves.toEqual({ kind: 'exit', code: 0 });
    expect(Buffer.concat(out)).toEqual(input);
  });

  hostsTest('a guest whose memory lies above 2 GiB of a wasm32 module reads and writes through the host', async ({ hosts, options }) => {
    const out: Buffer[] = [];
    const host = hosts({ stdin: new TextEncoder().encode('high\n'), stdout: (b) => out.push(Buffer.from(b)) });
    await expect(run(options(FORKED_CAT, host, { memoryBytes: 1536 << 20, compactReserveBytes: 2 ** 31 }))).resolves.toEqual({ kind: 'exit', code: 0 });
    expect(Buffer.concat(out).toString()).toBe('high\n');
  });

  // host.h says which functions a table may leave out and what the layer does without each.
  describe('a host table', () => {
    hostsTest('without required functions is refused by their names when the session is made, not at the first call that reaches them', async ({ options, hosts }) => {
      await expect(start(options(EXIT_ZERO, without(hosts(), 'statfs', 'readlink')))).rejects.toThrow(expect.objectContaining({ name: 'TypeError', message: expect.stringMatching(/readlink, statfs/) }));
    });

    hostsTest('without sleep, poll and link runs a guest that needs none', async ({ options, hosts }) => {
      await expect(run(options(EXIT_ZERO, without(hosts(), 'sleep', 'poll', 'link')))).resolves.toEqual({ kind: 'exit', code: 0 });
    });

    hostsTest('without sleep does not sleep: a guest that sleeps waits for the embedder', async ({ options, hosts }) => {
      using session = await start(options(sleeper(3600), without(hosts(), 'sleep')));
      expect(stepPastYields(session)).toEqual({ kind: 'wait', timeoutNs: expect.any(Number) });
    });

    hostsTest('without link stops by name the run of a guest that links a file', async ({ options, hosts }) => {
      await expect(run(options(LINK, without(hosts(), 'link')))).resolves.toMatchObject({ kind: 'stop', message: expect.stringMatching(/unimplemented link/) });
    });
  });

  describe('a failure of the host while the program is loaded', () => {
    const failedTest = hostsTest.extend('failed', ({ hosts }) => () => ({ ...hosts(), stat: failing(kind, 'EWHATEVER', 'stat'), open: failing(kind, 'EWHATEVER', 'open'), fstat: failing(kind, 'EWHATEVER', 'fstat') }) as unknown as RunOptions['host']);
    const refusal = expect.objectContaining({ code: 'ERR_ARMUSER_HOST', message: expect.stringMatching(/EWHATEVER/) });

    failedTest('rejects run with the code of the host, never a stop', async ({ options, failed }) => {
      await expect(run(options(elfWithInterpreter('/lib/ld-test.so.1'), failed()))).rejects.toThrow(refusal);
    });

    failedTest('rejects start with the code of the host', async ({ options, failed }) => {
      await expect(start(options(elfWithInterpreter('/lib/ld-test.so.1'), failed()))).rejects.toThrow(refusal);
    });
  });
});
