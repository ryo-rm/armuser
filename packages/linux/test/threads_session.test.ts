// A session of the plain module over a shared memory (armuser_linux_threads.wasm): the loader tells the module from the plain one by its imports and
// instantiates it over a shared memory of its own, the host functions see private copies of guest memory, `processors` is what the guest is told, and
// snapshots go between sessions of this module only.
import { describe, expect } from 'vitest';
import { linuxTest as test } from './fixtures.ts';
import { ArmuserError, restore, run, start, type RunOutcome, type StartOptions } from '@armuser/linux';
import { threadsModuleFingerprint } from '@armuser/linux/fingerprint';
import { SVC, movz, tinyElf } from '../../../tests/support/guest.ts';
import { HOST_KINDS, hostFactory } from '../../../tests/support/hosts.ts';
import { sharedRun } from '../dist/shared.js';
import { CUTS, EXPECTED, RESERVE, finish, guestOptions, sinks, stepUntil, text, tinyRun, type Loaded } from './snapshot_run.ts';

test('the fingerprint of the shipped module is that of its bytes', ({ sharedLinux: shared }) => {
  expect(threadsModuleFingerprint).toBe(shared.fingerprint);
});

describe('the loader', () => {
  test('instantiates the module over a shared memory with the maximum of wasm32, and gives what attaches workers', async ({ sharedLinux: shared }) => {
    using session = await start(tinyRun(shared));
    const given = sharedRun(session)!;
    expect(given.module).toBe(shared.module);
    expect(given.memory.buffer).toBeInstanceOf(SharedArrayBuffer);
    expect(given.memory.grow(0)).toBeGreaterThan(0);
    expect(typeof given.handle).toBe('number');
    expect(given.exports.armu_wasm_linux_workers_attached(given.handle)).toBe(0);
    expect(given.state()).toBe('running');
    expect(await finish(session)).toEqual({ kind: 'exit', code: 3 });
    expect(given.state()).toBe('freed');
  });

  test('gives nothing for a session of the plain module', async ({ loaded: plain }) => {
    using session = await start(tinyRun(plain));
    expect(sharedRun(session)).toBeUndefined();
  });
});

// The guest threads reads the auxiliary vector's random bytes (host.random, which crypto.getRandomValues fills on the memory host and refuses on a view
// of a SharedArrayBuffer), writes its lines, and runs threads on the stepping thread: the same output as on the plain module.
describe.each(HOST_KINDS)('on the %s host', (kind) => {
  const guestTest = test.extend('guest', ({ threads, hostsFor }) => async function (module: WebAssembly.Module): Promise<RunOutcome & { stdout: string }> {
    const out: Buffer[] = [];
    const host = hostsFor(kind)({ stdin: new Uint8Array(0), stdout: (b) => out.push(Buffer.from(b)), stderr: (b) => out.push(Buffer.from(b)) });
    const r = await run({ module, elf: threads, argv: ['threads'], host });
    return { ...r, stdout: Buffer.concat(out).toString() };
  });

  guestTest('a run writes what it writes on the plain module', async ({ guest, sharedLinux: shared, loaded: plain }) => {
    const [mine, theirs] = [await guest(shared.module), await guest(plain.module)];
    expect(mine).toEqual(theirs);
    expect(mine).toMatchObject({ kind: 'exit', code: 0 });
  });

  guestTest('a guest that reads files reads what the host wrote into its copies', async ({ snapshotRoot: root, snapshotElf: elf, sharedLinux: shared, hostsFor }) => {
    const first = sinks();
    using session = await start(guestOptions(shared, elf, hostsFor(kind, root)(first.io)));
    expect(await finish(session)).toEqual({ kind: 'exit', code: 0 });
    expect(text(first.out)).toBe(EXPECTED);
  });
});

// sched_getaffinity(0, 128, sp), then exit_group with the low byte of the mask: the processors the guest is told of, as bits.
const affinity = tinyElf([movz(0, 0), movz(1, 128), 0x910003e2 /* add x2, sp, #0 */, movz(8, 123), SVC, 0xf94003e0 /* ldr x0, [sp] */, movz(8, 94), SVC]);
const told = async (loaded: Loaded, more: Partial<StartOptions>): Promise<RunOutcome> => {
  using session = await start(tinyRun(loaded, { elf: affinity, ...more }));
  return await finish(session) as RunOutcome;
};

describe('processors', () => {
  test.for([[undefined, 0x1], [1, 0x1], [4, 0xf], [8, 0xff], [64, 0xff]] as const)('%s tells the guest of that many', async ([processors, mask], { sharedLinux: shared }) => {
    expect(await told(shared, processors === undefined ? {} : { processors })).toEqual({ kind: 'exit', code: mask });
  });

  test.for([0, 65, 1.5, Number.NaN])('%s is a RangeError, before the module is touched', async (processors, { sharedLinux: shared }) => {
    await expect(start(tinyRun(shared, { processors }))).rejects.toThrow(RangeError);
  });

  test('the plain module takes 1 and refuses more by name, since it tells the guest of one', async ({ loaded: plain }) => {
    expect(await told(plain, { processors: 1 })).toEqual({ kind: 'exit', code: 1 });
    await expect(start(tinyRun(plain, { processors: 2 }))).rejects.toMatchObject({ name: 'ArmuserError', code: 'ERR_ARMUSER_UNIMPL' });
  });

  test('a restore keeps the processors of the snapshot', async ({ sharedLinux: shared }) => {
    using session = await start(tinyRun(shared, { elf: affinity, processors: 4, exactBudget: true }));
    expect(session.step(2)).toEqual({ kind: 'yield' });
    const snapshot = session.snapshot();
    session.free();
    using restored = await restore({ ...shared, host: hostFactory('memory')(), snapshot });
    expect(await finish(restored)).toEqual({ kind: 'exit', code: 0xf });
  });
});

describe('snapshots', () => {
  test.for(Object.entries(CUTS))('a snapshot %s restores into a new instance of the module and the run ends as it would have', async ([_, until], { snapshotRoot, sharedLinux: shared, snapshotElf: elf }) => {
    const root = snapshotRoot;
    const hosts = hostFactory('memory', root), first = sinks();
    using session = await start(guestOptions(shared, elf, hosts(first.io)));
    expect(stepUntil(session, first.out, until).kind).toBe('yield');
    const snapshot = session.snapshot();
    session.free();
    expect(snapshot.globals.map(([name]) => name)).toContain('__stack_pointer');
    const rest = sinks(first.out);
    using restored = await restore({ ...shared, host: hosts(rest.io), snapshot });
    expect(await finish(restored)).toEqual({ kind: 'exit', code: 0 });
    expect(text(rest.out)).toBe(EXPECTED);
  });

  test.for([['plain', 'shared'], ['shared', 'plain']] as const)('a snapshot of the %s module does not restore into the %s one', async ([from, into], { sharedLinux: shared, loaded: plain }) => {
    const pick = (name: string): Loaded => (name === 'shared' ? shared : plain);
    using session = await start(tinyRun(pick(from)));
    const snapshot = session.snapshot();
    session.free();
    await expect(restore({ ...pick(into), host: hostFactory('memory')(), snapshot })).rejects.toMatchObject({ name: 'ArmuserError', code: 'ERR_ARMUSER_FINGERPRINT' });
  });

  test('save stores a snapshot that restores', async ({ sharedLinux: shared }) => {
    using session = await start(tinyRun(shared));
    let kept: Parameters<typeof restore>[0]['snapshot'] | undefined;
    await session.save((s) => { kept = s; });
    session.free();
    using restored = await restore({ ...shared, host: hostFactory('memory')(), snapshot: kept! });
    expect(await finish(restored)).toEqual({ kind: 'exit', code: 3 });
  });

  test('a compact snapshot is refused by name, since the module exports a mutable global, and the session goes on', async ({ sharedLinux: shared }) => {
    using session = await start(tinyRun(shared, { compactReserveBytes: RESERVE }));
    const error = (() => { try { session.compactSnapshot(); } catch (e) { return e; } })();
    expect(error).toBeInstanceOf(ArmuserError);
    expect(error).toMatchObject({ code: 'ERR_ARMUSER_UNIMPL', message: expect.stringContaining('__stack_pointer') });
    expect(await finish(session)).toEqual({ kind: 'exit', code: 3 });
  });
});
