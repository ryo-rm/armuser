// A signal sent from outside and not yet taken is pending state inside the copied memory: the restored run takes it in its first step, from a whole
// snapshot and from a compact one. The setting waitForSignal is in that memory too, and restore may override it (include/armuser/linux.h, "Signals from outside").
import { describe, expect } from 'vitest';
import { linuxTest as test } from './fixtures.ts';
import { restore, start, type ProcessExit, type Snapshot, type StartOptions } from '@armuser/linux';
import { COMPACT_FORMAT, compactPageSource, sparse } from '@armuser/linux/snapshot';
import { hostFactory } from '../../../tests/support/hosts.ts';
import { CAT, FUTEX_FOR_EVER, WAITING_FAMILY, stoppedChild } from './step_guests.ts';
import { RESERVE } from './snapshot_run.ts';

const waiting = () => new ReadableStream<Uint8Array>({ start() {} });
const SIGTERM = { kind: 'signal', signal: 'SIGTERM', signo: 15 };
const WAIT_FOR_EVER = { kind: 'wait', timeoutNs: null };
const DEADLOCK = { kind: 'stop', reason: 'deadlock' };

test.for(['full', 'sparse', 'compact'])('a %s snapshot carries 65 live processes', async (format, { loaded }) => {
  const host = hostFactory('memory');
  using session = await start({ ...loaded, host: host(), elf: WAITING_FAMILY, argv: ['guest'], memoryBytes: 6 << 20, waitForSignal: true, compactReserveBytes: format === 'compact' ? RESERVE : 0 });
  expect(session.step()).toMatchObject(WAIT_FOR_EVER);
  expect(session.memoryReport().run.processes).toBe(65);
  const compact = format === 'compact' ? session.compactSnapshot() : undefined;
  const snapshot = compact ?? (format === 'sparse' ? sparse(session.snapshot()) : session.snapshot());
  session.free();
  using restored = await restore({ ...loaded, host: host(), snapshot, pageSource: compact && compactPageSource(compact) });
  expect(restored.memoryReport().run.processes).toBe(65);
  expect(restored.sendSignal('SIGKILL', { pid: 164 })).toBe(true);
  expect(restored.step()).toMatchObject(WAIT_FOR_EVER);
  expect(restored.memoryReport().run.processes).toBe(64);
});

describe('a signal sent before a snapshot', () => {
  test.for([0, 100])('processExit reports a pending SIGKILL once after restore (tid %i)', async (tid, { loaded }) => {
    const hosts = hostFactory('memory');
    using session = await start({ ...loaded, host: hosts(), elf: FUTEX_FOR_EVER, argv: ['/bin/guest'] });
    expect(session.sendSignal('SIGKILL', { tid })).toBe(true);
    const host = hosts();
    const exits: ProcessExit[] = [];
    host.processExit = (event) => { exits.push(event); };
    using restored = await restore({ ...loaded, host, snapshot: session.snapshot() });
    expect(exits).toEqual([]);
    expect(restored.step()).toMatchObject({ kind: 'signal', signo: 9 });
    restored.step();
    expect(exits).toEqual([{
      size: 72, pid: 100, tid, wstatus: 9, signalCode: tid ? -6 : 0, faultAddress: 0n,
      senderPid: 0, senderUid: 0, comm: 'guest', threadComm: tid ? 'guest' : '',
    }]);
  });

  test.for([false, true])('a compact restore preserves whether the parent only peeked at a stop (%s)', async (peek, { loaded }) => {
    const hosts = hostFactory('memory');
    using session = await start({ ...loaded, elf: stoppedChild(peek), argv: ['guest'], host: hosts(), waitForSignal: true, compactReserveBytes: RESERVE });
    expect(session.step()).toMatchObject(WAIT_FOR_EVER);
    const compact = session.compactSnapshot();
    using restored = await restore({ ...loaded, host: hosts(), snapshot: { format: COMPACT_FORMAT, head: compact.head }, pageSource: compactPageSource(compact) });
    restored.sendSignal('SIGCONT', { pid: 100 });
    expect(restored.step()).toMatchObject({ kind: 'exit', code: peek ? 101 : 0 });
  });

  test('a stopped job stays stopped across restore until CONT', async ({ loaded }) => {
    const hosts = hostFactory('memory');
    using session = await start({ ...loaded, elf: FUTEX_FOR_EVER, argv: ['guest'], host: hosts(), waitForSignal: true });
    session.sendSignal('SIGSTOP');
    expect(session.step()).toMatchObject(WAIT_FOR_EVER);
    session.sendSignal('SIGTERM');
    const host = hosts();
    const changes: number[] = [];
    host.jobChange = (_pid, _pgid, word) => { changes.push(word); };
    using restored = await restore({ ...loaded, host, snapshot: session.snapshot() });
    expect(restored.step()).toMatchObject(WAIT_FOR_EVER);
    restored.sendSignal('SIGCONT');
    expect(restored.step()).toMatchObject(SIGTERM);
    expect(changes).toEqual([0xffff]);
  });

  test('is taken by the run restored from a whole snapshot', async ({ loaded }) => {
    const hosts = hostFactory('memory');
    using session = await start({ ...loaded, elf: CAT, argv: ['guest'], host: hosts({ stdin: waiting() }) });
    expect(session.step().kind).toBe('wait');
    expect(session.sendSignal('SIGTERM')).toBe(true);
    const snapshot = session.snapshot();
    using restored = await restore({ ...loaded, host: hosts({ stdin: waiting() }), snapshot });
    expect(restored.step()).toMatchObject(SIGTERM);
  });

  test('is taken by the run restored from a compact snapshot', async ({ loaded }) => {
    const hosts = hostFactory('memory');
    using session = await start({ ...loaded, elf: CAT, argv: ['guest'], host: hosts({ stdin: waiting() }), compactReserveBytes: RESERVE });
    expect(session.step().kind).toBe('wait');
    expect(session.sendSignal('SIGTERM')).toBe(true);
    const compact = session.compactSnapshot();
    using restored = await restore({ ...loaded, host: hosts({ stdin: waiting() }), snapshot: { format: COMPACT_FORMAT, head: compact.head }, pageSource: compactPageSource(compact) });
    expect(restored.step()).toMatchObject(SIGTERM);
  });

  test('stays pending in the run it was sent to: both runs take it',async ({ loaded }) => {
    const hosts = hostFactory('memory');
    using session = await start({ ...loaded, elf: CAT, argv: ['guest'], host: hosts({ stdin: waiting() }) });
    expect(session.step().kind).toBe('wait');
    expect(session.sendSignal('SIGTERM')).toBe(true);
    const snapshot = session.snapshot();
    using restored = await restore({ ...loaded, host: hosts({ stdin: waiting() }), snapshot });
    expect(session.step()).toMatchObject(SIGTERM);
    expect(restored.step()).toMatchObject(SIGTERM);
  });
});

describe('waitForSignal on restore', () => {
  const futex = (loaded: { module: WebAssembly.Module; fingerprint: string }, more: Partial<StartOptions> = {}): StartOptions =>
    ({ ...loaded, elf: FUTEX_FOR_EVER, argv: ['guest'], host: hostFactory('memory')(), ...more });
  const restoreOf = (loaded: { module: WebAssembly.Module; fingerprint: string }, snapshot: Snapshot, more: { waitForSignal?: boolean } = {}) =>
    restore({ ...loaded, host: hostFactory('memory')(), snapshot, ...more });

  test('keeps the setting of the snapshot when it is not given: set', async ({ loaded }) => {
    using session = await start(futex(loaded, { waitForSignal: true }));
    expect(session.step()).toMatchObject(WAIT_FOR_EVER);
    using restored = await restoreOf(loaded, session.snapshot());
    expect(restored.step()).toMatchObject(WAIT_FOR_EVER);
    expect(restored.sendSignal('SIGTERM')).toBe(true);
    expect(restored.step()).toMatchObject(SIGTERM);
  });

  test('keeps the setting of the snapshot when it is not given: not set', async ({ loaded }) => {
    using session = await start(futex(loaded));
    using restored = await restoreOf(loaded, session.snapshot());
    expect(restored.step()).toMatchObject(DEADLOCK);
  });

  test('sets it when true is given for a snapshot of a run that did not wait for a signal', async ({ loaded }) => {
    using session = await start(futex(loaded));
    using restored = await restoreOf(loaded, session.snapshot(), { waitForSignal: true });
    expect(restored.step()).toMatchObject(WAIT_FOR_EVER);
  });

  test('clears it when false is given for a snapshot of a run that waited for a signal', async ({ loaded }) => {
    using session = await start(futex(loaded, { waitForSignal: true }));
    expect(session.step()).toMatchObject(WAIT_FOR_EVER);
    using restored = await restoreOf(loaded, session.snapshot(), { waitForSignal: false });
    expect(restored.step()).toMatchObject(DEADLOCK);
  });

  test('is a boolean', async ({ loaded }) => {
    using session = await start(futex(loaded));
    await expect(restoreOf(loaded, session.snapshot(), { waitForSignal: 1 as unknown as boolean })).rejects.toThrow(TypeError);
  });

  test('applies to a compact snapshot too', async ({ loaded }) => {
    using session = await start(futex(loaded, { compactReserveBytes: RESERVE }));
    const compact = session.compactSnapshot();
    using restored = await restore({ ...loaded, host: hostFactory('memory')(), snapshot: { format: COMPACT_FORMAT, head: compact.head }, pageSource: compactPageSource(compact), waitForSignal: true });
    expect(restored.step()).toMatchObject(WAIT_FOR_EVER);
  });
});
