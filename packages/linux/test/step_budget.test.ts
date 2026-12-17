// What bounds a run: the budget of a run and of a step, an AbortSignal, and the size of the chunks of decoded code. The guests are assembled in step_guests.ts and run on
// the module the package ships, on each of the two hosts.
import { describe, expect } from 'vitest';
import { linuxTest as test } from './fixtures.ts';
import { run, start, type RunOptions } from '@armuser/linux';
import { B_SELF, tinyElf } from '../../../tests/support/guest.ts';
import { HOST_KINDS } from '../../../tests/support/hosts.ts';
import { SUM_TO_100, WRITE_LOOP } from './step_guests.ts';

describe.each(HOST_KINDS)('on the %s host', (kind) => {
  const optionsTest = test
    .extend('hosts', ({ hostsFor }) => hostsFor(kind))
    .extend('options', ({ module, hosts }) => (elf: Uint8Array, io: Parameters<typeof hosts>[0] = {}): RunOptions => ({ module, elf, argv: ['guest'], host: hosts(io) }));

  describe('a guest that writes in an endless loop', () => {
    const BUDGET = 20000000;

    optionsTest('is stopped by its budget', async ({ options }) => {
      await expect(run({ ...options(WRITE_LOOP), budget: BUDGET })).resolves.toEqual({ kind: 'yield' });
    });

    // linux.h: a system call is charged 1024, so the budget bounds how many a run makes.
    optionsTest('makes no more writes than its budget charges', async ({ options }) => {
      let writes = 0;
      await run({ ...options(WRITE_LOOP, { stdout: (b) => { writes += b.length; } }), budget: BUDGET });
      expect(writes).toBeGreaterThan(0);
      expect(writes).toBeLessThanOrEqual(BUDGET / 1024 + 2);
    });

    optionsTest('is stopped by an AbortSignal that fires from its own output', async ({ options }) => {
      const controller = new AbortController();
      let writes = 0;
      const host = options(WRITE_LOOP, { stdout: () => { if (++writes === 100) controller.abort(); } });
      await expect(run({ ...host, signal: controller.signal })).rejects.toMatchObject({ name: 'AbortError' });
    });
  });

  // The guest makes no system call, so nothing but the turns that drive gives the event loop lets the timer fire.
  optionsTest('a guest that only computes is stopped by an AbortSignal that fires from a timer', async ({ options }) => {
    const controller = new AbortController();
    setTimeout(() => controller.abort());
    await expect(run({ ...options(tinyElf([B_SELF])), signal: controller.signal })).rejects.toMatchObject({ name: 'AbortError' });
  });

  // linux.h, "The budget": a step returns once its charges reach the budget whatever the guest does, and an instruction is charged as it was given to run (a
  // step may run up to 1024 more: "the 1024 of armu_cpu_run more for each entry into the core"). Counted in charges, which are what Session.charged() reports.
  optionsTest.for([1, 1000, 100000])('a guest that only computes is charged what a step of %i gives it, and the step yields', async (budget, { options }) => {
    using session = await start(options(tinyElf([B_SELF])));
    expect(session.step(budget)).toEqual({ kind: 'yield' });
    expect(session.charged()).toBeGreaterThanOrEqual(budget);
    expect(session.charged()).toBeLessThanOrEqual(budget + 1024);
  });

  describe('codeChunkInsns', () => {
    optionsTest.for([undefined, 0, 32, 512, 1024])('%s gives the same run', async (codeChunkInsns, { options }) => {
      await expect(run({ ...options(SUM_TO_100), codeChunkInsns })).resolves.toEqual({ kind: 'exit', code: 186 });
    });

    optionsTest('a number that is no chunk size is a RangeError', async ({ options }) => {
      await expect(run({ ...options(SUM_TO_100), codeChunkInsns: 48 })).rejects.toThrow(RangeError);
    });
  });
});
