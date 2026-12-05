// What a step and a run return (Outcome of @armuser/linux): the union on `kind`, the exit and the signal as child_process and wait(2) have them, the stop
// by name with its reason, the yield that a budget ends a run with, and the rejection of an abort. The guests are a few hand-assembled instructions,
// run on the module the package ships and on each of the two hosts.
import { afterEach, beforeAll, beforeEach, describe, expect, test } from 'vitest';
import { drive, run, start, type RunOptions, type Session } from '@armuser/linux';
import { B_SELF, SVC, movk, movz, tinyElf } from '../../../tests/support/guest.ts';
import { HOST_KINDS, hostFactory } from '../../../tests/support/hosts.ts';
import { shippedModule } from './module.ts';

const exit = (status: number) => [movz(0, status), movz(8, 94), SVC];   // exit_group(status)
const kill = (signo: number) => [movz(8, 172), SVC, movz(8, 129), movz(1, signo), SVC];   // getpid(); kill(x0, signo): x0 already holds the pid
const LOAD_AT_0 = [movz(1, 0), 0xf9400020];   // ldr x0, [x1] at address 0
const PTRACE = [movz(8, 117), SVC];
const CALL_REGION = [movz(16, 0x10), movk(16, 0x8000, 2), 0xd63f0200];   // x16 = 0x800000000010; blr x16
// A well-formed file of another machine: x86-64.
const x86 = () => { const elf = tinyElf(exit(0)); elf.writeUInt16LE(62, 18); return elf; };

let module: WebAssembly.Module;
beforeAll(async () => { module = await shippedModule(); });

describe.each(HOST_KINDS)('on the %s host', (kind) => {
  const hosts = hostFactory(kind);
  const options = (words: number[]) => ({ module, elf: tinyElf(words), argv: ['tiny'], host: hosts() });
  const guest = (words: number[], more: Partial<RunOptions> = {}) => run({ ...options(words), ...more });

  describe('a run', () => {
    test.each([7, 0])('of a guest that exits with %d is { kind: "exit", code }', async (status) => {
      await expect(guest(exit(status))).resolves.toEqual({ kind: 'exit', code: status });
    });

    // As wait(2) tells a child that a signal killed.
    test.each([
      ['SIGTERM', 15, kill(15), 'the program was killed by signal 15'],
      ['SIGRTMIN', 34, kill(34), 'the program was killed by signal 34'],
      ['SIGRTMIN+6', 40, kill(40), 'the program was killed by signal 40'],
      ['SIGSEGV', 11, LOAD_AT_0, 'the program was killed by signal 11 (data read at 0x0, pc 0x40007c)'],
    ])('of a guest that %s ends is { kind: "signal" } with the name, the number and where it happened', async (signal, signo, words, message) => {
      await expect(guest(words)).resolves.toEqual({ kind: 'signal', signal, signo, coreDumped: false, pid: 100, message });
    });

    test('of a guest that asks for what the layer does not implement is a stop with the reason "unimplemented", the message and the pid', async () => {
      await expect(guest(PTRACE)).resolves.toEqual({ kind: 'stop', reason: 'unimplemented', message: 'unimplemented system call ptrace (117)', pid: 100 });
    });

    test('that its budget ends is { kind: "yield" }', async () => {
      await expect(guest([B_SELF], { budget: 100000 })).resolves.toEqual({ kind: 'yield' });
    });
  });

  // A program that cannot be loaded is no outcome of a run that never began: the rejection carries the code armu_linux_exec returned.
  describe.each([
    ['bytes that are no ELF file', 'ERR_ARMUSER_FORMAT', () => new Uint8Array(100).fill(120)],
    ['a program of another machine', 'ERR_ARMUSER_UNIMPL', x86],
  ])('%s', (_, code, elf) => {
    const refusal = () => expect.objectContaining({ name: 'ArmuserError', code, message: expect.stringMatching(/./) });

    test(`rejects run with ${code}`, async () => {
      await expect(run({ ...options([]), elf: elf() })).rejects.toThrow(refusal());
    });

    test(`rejects start with ${code}`, async () => {
      await expect(start({ ...options([]), elf: elf() })).rejects.toThrow(refusal());
    });
  });

  describe('a session of a guest that loops', () => {
    let session: Session;
    beforeEach(async () => { session = await start(options([B_SELF])); });
    afterEach(() => session.free());

    test('rejects a second drive with ERR_ARMUSER_BUSY while a drive steps it', async () => {
      const first = drive(session, { budget: 5e6 });
      await expect(drive(session, { budget: 1000 })).rejects.toMatchObject({ name: 'ArmuserError', code: 'ERR_ARMUSER_BUSY' });
      await first;
    });

    test('the drive that a second one interrupted goes on to its own outcome', async () => {
      const first = drive(session, { budget: 5e6 });
      await drive(session, { budget: 1000 }).catch(() => {});
      await expect(first).resolves.toEqual({ kind: 'yield' });
    });

    test('is free to be driven again once the first drive has settled', async () => {
      await drive(session, { budget: 5e6 });
      await expect(drive(session, { budget: 1000 })).resolves.toEqual({ kind: 'yield' });
    });

    test('is still running after the budget of a drive ended', async () => {
      await drive(session, { budget: 50000 });
      expect(session.state).toBe('running');
    });

    test('steps on after the budget of a drive ended', async () => {
      await drive(session, { budget: 50000 });
      expect(session.step(1000)).toEqual({ kind: 'yield' });
    });

    test('a step with a negative budget is a RangeError', () => {
      expect(() => session.step(-1)).toThrow(RangeError);
    });
  });

  describe('a session of a guest that exits with 3', () => {
    let session: Session;
    beforeEach(async () => { session = await start(options(exit(3))); });
    afterEach(() => session.free());

    test('a step without a budget runs it to its outcome', () => {
      expect(session.step()).toEqual({ kind: 'exit', code: 3 });
    });

    test('a step after the run has ended returns the same outcome again', () => {
      session.step();
      expect(session.step(1000)).toEqual({ kind: 'exit', code: 3 });
    });
  });

  // Only a run that asked for a hostcall region meets the kind (linux.h: it is for a run that asked for one).
  test('a branch into the hostcall region of a session started with one is { kind: "hostcall" } with the thread and the address', async () => {
    const session = await start({ ...options(CALL_REGION), hostcallRegionSize: 4096 });
    try {
      expect(session.step()).toEqual({ kind: 'hostcall', pid: 100, tid: 100, addr: 2 ** 47 + 0x10 });
    } finally {
      session.free();
    }
  });

  describe('an abort', () => {
    // The guest never ends, so the abort lands in a run that is in progress whenever the timer fires.
    test('while the run is in progress rejects it with the reason of the signal, as fetch does', async () => {
      const controller = new AbortController(), reason = new Error('enough');
      setTimeout(() => controller.abort(reason));
      await expect(guest([B_SELF], { signal: controller.signal })).rejects.toBe(reason);
    });

    test('before the run rejects it with an AbortError', async () => {
      await expect(guest([B_SELF], { signal: AbortSignal.abort() })).rejects.toMatchObject({ name: 'AbortError' });
    });
  });
});
