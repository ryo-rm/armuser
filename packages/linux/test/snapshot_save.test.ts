// Session.save (include/armuser/linux.h, "Snapshot and restore"): the session is stopped while the store runs, and a store that fails leaves it running.
import { describe, expect } from 'vitest';
import { linuxTest as test } from './fixtures.ts';
import { restore, start, type Snapshot } from '@armuser/linux';
import { hostFactory } from '../../../tests/support/hosts.ts';
import { TINY_OUTCOME, finish, tinyRun } from './snapshot_run.ts';

describe('save', () => {
  test('stops the session while the store runs: a step is refused with "saving"', async ({ loaded }) => {
    using session = await start(tinyRun(loaded));
    await session.save(async () => {
      await Promise.resolve();
      expect(() => session.step(1000)).toThrow(/saving/);
    });
  });

  test('leaves the session stopped after the store resolved: a step and a snapshot are refused with "saved"', async ({ loaded }) => {
    using session = await start(tinyRun(loaded));
    await session.save(async () => {});
    expect(() => session.step(1000)).toThrow(/saved/);
    expect(() => session.snapshot()).toThrow(/saved/);
  });

  test('hands the store a snapshot that restores to the outcome of the run', async ({ loaded }) => {
    using session = await start(tinyRun(loaded));
    let kept: Snapshot | undefined;
    await session.save((snapshot) => { kept = snapshot; });
    session.free();
    using restored = await restore({ ...loaded, host: hostFactory('memory')(), snapshot: kept as Snapshot });
    await expect(finish(restored)).resolves.toEqual(TINY_OUTCOME);
  });

  test.for([
    ['rejects', async () => { throw new Error('the store is full'); }],
    ['throws', () => { throw new Error('the store is full'); }],
  ] as const)('rejects with the error of a store that %s, and the session runs on to its outcome', async ([_, store], { loaded }) => {
    using session = await start(tinyRun(loaded));
    await expect(session.save(store)).rejects.toThrow('the store is full');
    expect(session.step()).toEqual(TINY_OUTCOME);
  });

  test('refuses a second save while the first is pending, with "saving"', async ({ loaded }) => {
    using session = await start(tinyRun(loaded));
    let release!: () => void;
    const pending = session.save(() => new Promise<void>((resolve) => { release = resolve; }));
    await expect(session.save(async () => {})).rejects.toThrow(/saving/);
    release();
    await pending;
  });

  test('is refused after free() during a pending save whose store rejects: the session is freed and nothing runs on the released handle', async ({ loaded }) => {
    using session = await start(tinyRun(loaded));
    let fail!: (why: Error) => void;
    const pending = session.save(() => new Promise<void>((_, reject) => { fail = reject; }));
    session.free();
    fail(new Error('the store is full'));
    await expect(pending).rejects.toThrow('the store is full');
    expect(() => session.step(1000)).toThrow(/freed/);
    expect(() => session.snapshot()).toThrow(/freed/);
  });

  test('can be followed by a second free() of the session, which does not release the handle twice', async ({ loaded }) => {
    using session = await start(tinyRun(loaded));
    session.free();
    expect(() => session.free()).not.toThrow();
  });
});
