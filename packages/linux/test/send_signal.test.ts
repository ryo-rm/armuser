// Session.sendSignal: a signal from the embedder, which the guest takes as one from outside its pid namespace.
import { describe, expect } from 'vitest';
import { kernelOutput, linuxTest as base } from './fixtures.ts';
import { start, type ProcessExit } from '@armuser/linux';
import { memoryHost } from '@armuser/linux/host-memory';
import { nodeHost } from '@armuser/linux/host-node';
import { movk, movz, SVC, tinyElf } from '../../../tests/support/guest.ts';
import { HOST_KINDS, ending } from '../../../tests/support/hosts.ts';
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

  test.for([
    { words: [movz(9, 8), movk(9, 1, 2), 0xf900013f], wstatus: 11, signalCode: 1, faultAddress: 0x100000008n, senderPid: 0, senderUid: 0 },
    { words: [movz(0, 100), movz(1, 15), movz(8, 129), SVC], wstatus: 15, signalCode: 0, faultAddress: 0n, senderPid: 100, senderUid: 1234 },
    { words: [movz(0, 100), movz(1, 11), movz(8, 130), SVC], wstatus: 11, signalCode: -6, faultAddress: 0n, senderPid: 100, senderUid: 1234 },
  ])('processExit distinguishes a fault from a sent signal (si_code $signalCode)', async ({ words, ...info }, { module, hosts }) => {
    const host = hosts();
    const exits: ProcessExit[] = [];
    host.processExit = event => { exits.push(event); };
    using session = await start({ module, elf: tinyElf(words), argv: ['guest'], host, uid: 1234 });
    expect(session.step().kind).toBe('signal');
    expect(exits).toEqual([{ size: 72, pid: 100, tid: 100, comm: 'guest', threadComm: 'guest', ...info }]);
  });

  test('jobChange observes each transition once on the next step', async ({ module, hosts }) => {
    const host = hosts();
    const changes: number[][] = [];
    host.jobChange = (...event) => { changes.push(event); };
    using session = await start({ module, elf: FUTEX_FOR_EVER, argv: ['guest'], host, waitForSignal: true });
    session.sendSignal('SIGSTOP');
    expect(session.step().kind).toBe('wait');
    session.sendSignal('SIGSTOP');
    expect(session.step().kind).toBe('wait');
    session.sendSignal('SIGCONT');
    expect(changes).toEqual([[100, 100, 0x137f]]);
    expect(session.step().kind).toBe('wait');
    session.sendSignal('SIGKILL');
    expect(session.step().kind).toBe('signal');
    expect(changes).toEqual([[100, 100, 0x137f], [100, 100, 0xffff]]);
  });

  test('jobChange reports continues in signal order across processes', async ({ module, hosts }) => {
    const host = hosts();
    const changes: number[][] = [];
    host.jobChange = (...event) => { changes.push(event); };
    using session = await start({ module, elf: GROUP_OF_TWO, argv: ['guest'], host, waitForSignal: true });
    expect(session.step().kind).toBe('wait');
    for (const pid of [101, 102]) {
      expect(session.sendSignal('SIGSTOP', { pid })).toBe(true);
      expect(session.step().kind).toBe('wait');
    }
    for (const pid of [102, 101]) expect(session.sendSignal('SIGCONT', { pid })).toBe(true);
    expect(changes).toEqual([[101, 101, 0x137f], [102, 101, 0x137f]]);
    expect(session.step().kind).toBe('wait');
    expect(changes.slice(2)).toEqual([[102, 101, 0xffff], [101, 101, 0xffff]]);
  });

  test('a jobChange exception fails the step', async ({ module, hosts }) => {
    const host = hosts();
    host.jobChange = () => { throw new Error('job notice'); };
    using session = await start({ module, elf: FUTEX_FOR_EVER, argv: ['guest'], host, waitForSignal: true });
    session.sendSignal('SIGSTOP');
    expect(() => session.step()).toThrow('job notice');
    expect(session.state).toBe('failed');
  });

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

  test('a stopped process waits for CONT or KILL', async ({ module, hosts }) => {
    const stdin = new ReadableStream<Uint8Array>({ start() {} });
    using session = await start({ module, elf: CAT, argv: ['guest'], host: hosts({ stdin }), waitForSignal: true });
    expect(session.step().kind).toBe('wait');
    expect(session.sendSignal('SIGSTOP')).toBe(true);
    expect(session.step()).toMatchObject({ kind: 'wait', timeoutNs: null });
    expect(session.sendSignal('SIGCONT')).toBe(true);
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
