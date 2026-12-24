// What a step and a run return (Outcome of @armuser/linux): the union on `kind`, the exit and the signal as child_process and wait(2) have them, the stop
// by name with its reason, the yield that a budget ends a run with, and the rejection of an abort. The guests are a few hand-assembled instructions,
// run on the module the package ships and on each of the two hosts.
import { describe, expect } from 'vitest';
import { linuxTest as test } from './fixtures.ts';
import { drive, run, start, type RunOptions } from '@armuser/linux';
import { B_SELF, SVC, movk, movz, tinyElf } from '../../../tests/support/guest.ts';
import { HOST_KINDS } from '../../../tests/support/hosts.ts';

const exit = (status: number) => [movz(0, status), movz(8, 94), SVC];   // exit_group(status)
const kill = (signo: number) => [movz(8, 172), SVC, movz(8, 129), movz(1, signo), SVC];   // getpid(); kill(x0, signo): x0 already holds the pid
const LOAD_AT_0 = [movz(1, 0), 0xf9400020];   // ldr x0, [x1] at address 0
// mremap(0x10000, 0, 4096, 0): an old size of 0, which the layer does not have.
const UNSUPPORTED = [movz(0, 0), movk(0, 1, 1), movz(1, 0), movz(2, 4096), movz(3, 0), movz(8, 216), SVC];
const CALL_REGION = [movz(16, 0x10), movk(16, 0x8000, 2), 0xd63f0200];   // x16 = 0x800000000010; blr x16
// A well-formed file of another machine: x86-64.
const x86 = () => { const elf = tinyElf(exit(0)); elf.writeUInt16LE(62, 18); return elf; };

describe.each(HOST_KINDS)('on the %s host', (kind) => {
  const optionsTest = test
    .extend('hosts', ({ hostsFor }) => hostsFor(kind))
    .extend('options', ({ module, hosts }) => (words: number[]) => ({ module, elf: tinyElf(words), argv: ['tiny'], host: hosts() }))
    .extend('guest', ({ options }) => (words: number[], more: Partial<RunOptions> = {}) => run({ ...options(words), ...more }));

  describe('a run', () => {
    optionsTest.for([7, 0])('of a guest that exits with %d is { kind: "exit", code }', async (status, { guest }) => {
      await expect(guest(exit(status))).resolves.toEqual({ kind: 'exit', code: status });
    });

    // As wait(2) tells a child that a signal killed.
    optionsTest.for([
      ['SIGTERM', 15, kill(15), 'the program was killed by signal 15'],
      ['SIGRTMIN', 34, kill(34), 'the program was killed by signal 34'],
      ['SIGRTMIN+6', 40, kill(40), 'the program was killed by signal 40'],
      ['SIGSEGV', 11, LOAD_AT_0, 'the program was killed by signal 11 (data read at 0x0, pc 0x40007c)'],
    ] as const)('of a guest that %s ends is { kind: "signal" } with the name, the number and where it happened', async ([signal, signo, words, message], { guest }) => {
      await expect(guest(words)).resolves.toEqual({ kind: 'signal', signal, signo, coreDumped: false, pid: 100, message });
    });

    optionsTest('of a guest that asks for what the layer does not implement is a stop with the reason "unimplemented", the message and the pid', async ({ guest }) => {
      await expect(guest(UNSUPPORTED)).resolves.toEqual({ kind: 'stop', reason: 'unimplemented', message: 'unimplemented mremap with an old size of 0', pid: 100 });
    });

    optionsTest('that its budget ends is { kind: "yield" }', async ({ guest }) => {
      await expect(guest([B_SELF], { budget: 100000 })).resolves.toEqual({ kind: 'yield' });
    });
  });

  // A program that cannot be loaded is no outcome of a run that never began: the rejection carries the code armu_linux_exec returned.
  describe.each([
    ['bytes that are no ELF file', 'ERR_ARMUSER_FORMAT', () => new Uint8Array(100).fill(120)],
    ['a program of another machine', 'ERR_ARMUSER_UNIMPL', x86],
  ])('%s', (_, code, elf) => {
    const refusal = () => expect.objectContaining({ name: 'ArmuserError', code, message: expect.stringMatching(/./) });

    optionsTest(`rejects run with ${code}`, async ({ options }) => {
      await expect(run({ ...options([]), elf: elf() })).rejects.toThrow(refusal());
    });

    optionsTest(`rejects start with ${code}`, async ({ options }) => {
      await expect(start({ ...options([]), elf: elf() })).rejects.toThrow(refusal());
    });
  });

  describe('a session of a guest that loops', () => {
    optionsTest('rejects a second drive with ERR_ARMUSER_BUSY while a drive steps it', async ({ options }) => {
      using session = await start(options([B_SELF]));
      const first = drive(session, { budget: 5e6 });
      await expect(drive(session, { budget: 1000 })).rejects.toMatchObject({ name: 'ArmuserError', code: 'ERR_ARMUSER_BUSY' });
      await first;
    });

    optionsTest('the drive that a second one interrupted goes on to its own outcome', async ({ options }) => {
      using session = await start(options([B_SELF]));
      const first = drive(session, { budget: 5e6 });
      await drive(session, { budget: 1000 }).catch(() => {});
      await expect(first).resolves.toEqual({ kind: 'yield' });
    });

    optionsTest('is free to be driven again once the first drive has settled', async ({ options }) => {
      using session = await start(options([B_SELF]));
      await drive(session, { budget: 5e6 });
      await expect(drive(session, { budget: 1000 })).resolves.toEqual({ kind: 'yield' });
    });

    optionsTest('is still running after the budget of a drive ended', async ({ options }) => {
      using session = await start(options([B_SELF]));
      await drive(session, { budget: 50000 });
      expect(session.state).toBe('running');
    });

    optionsTest('steps on after the budget of a drive ended', async ({ options }) => {
      using session = await start(options([B_SELF]));
      await drive(session, { budget: 50000 });
      expect(session.step(1000)).toEqual({ kind: 'yield' });
    });

    optionsTest('a step with a negative budget is a RangeError', async ({ options }) => {
      using session = await start(options([B_SELF]));
      expect(() => session.step(-1)).toThrow(RangeError);
    });
  });

  describe('a session of a guest that exits with 3', () => {
    optionsTest('a step without a budget runs it to its outcome', async ({ options }) => {
      using session = await start(options(exit(3)));
      expect(session.step()).toEqual({ kind: 'exit', code: 3 });
    });

    optionsTest('a step after the run has ended returns the same outcome again', async ({ options }) => {
      using session = await start(options(exit(3)));
      session.step();
      expect(session.step(1000)).toEqual({ kind: 'exit', code: 3 });
    });
  });

  // Only a run that asked for a hostcall region meets the kind (linux.h: it is for a run that asked for one).
  optionsTest('a branch into the hostcall region of a session started with one is { kind: "hostcall" } with the thread and the address', async ({ options }) => {
    using session = await start({ ...options(CALL_REGION), hostcallRegionSize: 4096 });
    expect(session.step()).toEqual({ kind: 'hostcall', pid: 100, tid: 100, addr: 2 ** 47 + 0x10 });
  });

  describe('an abort', () => {
    // The guest never ends, so the abort lands in a run that is in progress whenever the timer fires.
    optionsTest('while the run is in progress rejects it with the reason of the signal, as fetch does', async ({ guest }) => {
      const controller = new AbortController(), reason = new Error('enough');
      setTimeout(() => controller.abort(reason));
      await expect(guest([B_SELF], { signal: controller.signal })).rejects.toBe(reason);
    });

    optionsTest('before the run rejects it with an AbortError', async ({ guest }) => {
      await expect(guest([B_SELF], { signal: AbortSignal.abort() })).rejects.toMatchObject({ name: 'AbortError' });
    });
  });
});
