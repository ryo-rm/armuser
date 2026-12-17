// Threads, futexes and faults as signals: tests/e2e/guest/threads.c, a C program against raw system calls that the build compiles for AArch64 Linux
// (build/guests/threads). The guest runs once for the output of all its parts; each line of its output is one behaviour, and the exit status is another.
import { describe, expect } from 'vitest';
import { linuxTest as base } from './fixtures.ts';
import { run, type RunOutcome } from '@armuser/linux';
import { nodeHost } from '@armuser/linux/host-node';
import { memoryHost } from '@armuser/linux/host-memory';
import { HOST_KINDS } from '../../../tests/support/hosts.ts';

const test = base
  .extend('guest', { scope: 'file' }, ({ threads: elf, module }) => async function (kind: 'node' | 'memory', args: string[]): Promise<RunOutcome & { stdout: string; stderr: string }> {
    expect(elf.readUInt16LE(18), 'the guest is an AArch64 ELF file').toBe(183);
    const out: Buffer[] = [], err: Buffer[] = [];
    const io = { stdin: new Uint8Array(0), stdout: (b: Uint8Array) => out.push(Buffer.from(b)), stderr: (b: Uint8Array) => err.push(Buffer.from(b)) };
    using node = kind === 'node' ? nodeHost(io) : undefined;
    const r = await run({ module, elf, argv: ['threads', ...args], host: node ?? memoryHost(io) });
    return { ...r, stdout: Buffer.concat(out).toString(), stderr: Buffer.concat(err).toString() };
  })
  .extend('completed', { scope: 'file' }, async ({ guest }) => {
    const complete = async (kind: 'node' | 'memory') => {
      const r = await guest(kind, []);
      return { r, lines: r.stdout.split('\n') };
    };
    return { node: await complete('node'), memory: await complete('memory') };
  });

const LINES: [string, string][] = [
    ['threads share a counter under a futex mutex', 'counter 80000 ids 1 2 3 4'],
    ['threads take turns', 'turns abababababababab'],
    ['a fault is a signal on the alternate stack', 'segv signal 11 code 1 addr 8 far 8 esr 1 write 1 altstack 1'],
    ['a fault in a thread is a signal in that thread', 'thread segv addr 16 in thread 1 altstack 0'],
    ['a signal interrupts a thread', 'usr1 signal 10 in thread 1 interrupted 1'],
    ['a trap is SIGTRAP', 'trap signal 5 code 1'],
    ['an undefined instruction is SIGILL', 'ill signal 4 code 1'],
    ['a futex wait with a deadline times out', 'timeout -110 sleep 0'],
];

describe.each(HOST_KINDS)('on the %s host', (kind) => {
  describe('the guest threads, run to its end', () => {
    const resultTest = test.extend('result', ({ completed }) => completed[kind]);

    resultTest('exits with 0 and writes nothing to standard error', ({ result: { r } }) => {
      expect([r.kind, r.stderr]).toEqual(['exit', '']);
      expect(r).toMatchObject({ code: 0 });
    });

    resultTest.for(LINES)('%s', ([_, line], { result: { lines } }) => {
      expect(lines).toContain(line);
    });

    resultTest('writes nothing else', ({ result: { lines } }) => {
      expect(lines).toEqual([...LINES.map(([, l]) => l), '']);
    });
  });

  test('a fault in a thread with the default action ends the program by SIGSEGV', async ({ guest }) => {
    const r = await guest(kind, ['crash']);
    expect({ kind: r.kind, signal: (r as { signal?: string }).signal, signo: (r as { signo?: number }).signo }).toEqual({ kind: 'signal', signal: 'SIGSEGV', signo: 11 });
    expect((r as { message: string }).message).toMatch(/^the program was killed by signal 11 \(data write at 0x8, pc 0x[0-9a-f]+\)$/);
  });

  test('threads that all wait for a futex stop the run as a deadlock', async ({ guest }) => {
    const r = await guest(kind, ['deadlock']);
    expect(r).toMatchObject({ kind: 'stop', reason: 'deadlock', message: 'deadlock: every thread waits in a system call that nothing in the run can end: futex' });
  });
});
