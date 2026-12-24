// Session.sendSignal: a signal from the embedder, which the guest takes as one from outside its pid namespace.
import { describe, expect } from 'vitest';
import { linuxTest as base } from './fixtures.ts';
import { start } from '@armuser/linux';
import { memoryHost } from '@armuser/linux/host-memory';
import { nodeHost } from '@armuser/linux/host-node';
import { HOST_KINDS, ending } from '../../../tests/support/hosts.ts';
import { kernelOutput } from '../../../tests/support/linux_programs.ts';
import { CAT, FUTEX_FOR_EVER, GROUP_OF_TWO, stepPastYields } from './step_guests.ts';

const SIGOUTSIDE_SIGNALS = [
  ['SIGUSR1'], ['SIGUSR2'], ['SIGUSR1'],
  ['SIGUSR1'], ['SIGUSR2'], ['SIGUSR1'],
  ['SIGUSR1'], ['SIGUSR2'], ['SIGUSR1'], ['SIGUSR1'],
  ['SIGUSR1'],
  ['SIGUSR1'],
  ['SIGUSR1'],
  ['SIGUSR1', { tid: 100 }],
] as const;

describe.each(HOST_KINDS)('on the %s host', (kind) => {
  const test = base.extend('hosts', ({ hostsFor }) => hostsFor(kind));

  test('sendSignal ends a guest that waits for standard input', async ({ module, hosts }) => {
    const stdin = new ReadableStream<Uint8Array>({ start() {} });
    using session = await start({ module, elf: CAT, argv: ['guest'], host: hosts({ stdin }) });
    expect(session.step().kind).toBe('wait');
    expect(session.sendSignal('SIGTERM')).toBe(true);
    expect(session.step()).toMatchObject({ kind: 'signal', signal: 'SIGTERM', signo: 15 });
  });

  test('a program sees of a sender outside the run what Linux shows it of a sender outside its namespace', async ({ module, program, resources }) => {
    const out: Buffer[] = [];
    const io = { stdout: (chunk: Uint8Array) => { out.push(Buffer.from(chunk)); } };
    // The memory host moves its clock over a timed wait inside a step, which would end the timed calls before the signal.
    const host = kind === 'memory' ? memoryHost({ sleep: false, ...io }) : resources.use(nodeHost(io));
    using session = await start({ module, elf: await program('sigoutside'), argv: ['/bin/sigoutside', 'outside'], waitForSignal: true, host });
    let outcome = stepPastYields(session);
    for (const [signal, target] of SIGOUTSIDE_SIGNALS) {
      expect(outcome).toMatchObject({ kind: 'wait' });
      expect(session.sendSignal(signal, target)).toBe(true);
      outcome = stepPastYields(session);
    }
    expect(Buffer.concat(out).toString('latin1') + ending(outcome)).toBe(kernelOutput('sigoutside'));
  });

  test('sendSignal to a process group reaches every process of it and answers false for a group that does not exist', async ({ module, hosts }) => {
    using session = await start({ module, elf: GROUP_OF_TWO, argv: ['guest'], host: hosts(), waitForSignal: true });
    expect(session.step()).toMatchObject({ kind: 'wait' });
    expect(session.sendSignal('SIGUSR1', { pgid: 999 })).toBe(false);
    expect(session.sendSignal(0, { pgid: 101 })).toBe(true);
    expect(session.sendSignal('SIGUSR1', { pgid: 101 })).toBe(true);
    expect(session.step()).toMatchObject({ kind: 'exit', code: 20 });
  });

  test('sendSignal takes a group alone and a group that is a whole number from 1 to 2147483647', async ({ module, hosts }) => {
    using session = await start({ module, elf: FUTEX_FOR_EVER, argv: ['guest'], host: hosts(), waitForSignal: true });
    expect(session.step()).toMatchObject({ kind: 'wait' });
    for (const pgid of [0, -1, 1.5, 2 ** 31, Number.NaN]) expect(() => session.sendSignal('SIGUSR1', { pgid })).toThrow(RangeError);
    expect(() => session.sendSignal('SIGUSR1', { pgid: 100, pid: 100 })).toThrow(TypeError);
    expect(() => session.sendSignal('SIGUSR1', { pgid: 100, tid: 100 })).toThrow(TypeError);
    expect(session.sendSignal('SIGUSR1', { pgid: 100 })).toBe(true);
  });

  test('sendSignal refuses a stop signal and the guest goes on waiting', async ({ module, hosts }) => {
    const stdin = new ReadableStream<Uint8Array>({ start() {} });
    using session = await start({ module, elf: CAT, argv: ['guest'], host: hosts({ stdin }) });
    expect(session.step().kind).toBe('wait');
    expect(() => session.sendSignal('SIGSTOP')).toThrowError(expect.objectContaining({ code: 'ERR_ARMUSER_UNIMPL' }));
    expect(session.step().kind).toBe('wait');
  });

  test('a guest that waits for nothing but a signal stops as a deadlock, or waits for one when waitForSignal is set', async ({ module, hosts }) => {
    {
      using session = await start({ module, elf: FUTEX_FOR_EVER, argv: ['guest'], host: hosts() });
      expect(session.step()).toMatchObject({ kind: 'stop', reason: 'deadlock' });
    }
    using session = await start({ module, elf: FUTEX_FOR_EVER, argv: ['guest'], host: hosts(), waitForSignal: true });
    expect(session.step()).toMatchObject({ kind: 'wait', timeoutNs: null });
    expect(session.sendSignal('SIGTERM')).toBe(true);
    expect(session.step()).toMatchObject({ kind: 'signal', signal: 'SIGTERM', signo: 15 });
  });

  test('waitForSignal is a boolean', async ({ module, hosts }) => {
    await expect(start({ module, elf: FUTEX_FOR_EVER, argv: ['guest'], host: hosts(), waitForSignal: 1 as unknown as boolean })).rejects.toThrow(TypeError);
  });
});
