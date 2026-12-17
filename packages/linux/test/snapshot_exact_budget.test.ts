// exactBudget (include/armuser/linux.h, armu_linux_config.exact_budget) is state of the run, so a snapshot keeps it: a child and its parent, in the program
// `turns` of guests/snapshot.c, write a letter each after each of eight rounds of different lengths, and the order of the letters tells where every turn ended.
import { describe, expect } from 'vitest';
import { linuxTest as test } from './fixtures.ts';
import { drive, restore, start, type Session } from '@armuser/linux';
import { HOST_KINDS } from '../../../tests/support/hosts.ts';
import { guestOptions, sinks, text } from './snapshot_run.ts';

// Steps by `size` until the run ends or `stop` says the cut is here.
function stepped(session: Session, size: number, stop?: () => boolean) {
  for (let steps = 0; steps < 1000000; steps++) {
    const r = session.step(size);
    if (r.kind !== 'yield' || stop?.()) return r;
  }
  throw new Error('the run did not end');
}

describe.each(HOST_KINDS)('on the %s host', (kind) => {
  const turnOptionsTest = test
    .extend('hosts', ({ hostsFor }) => hostsFor(kind))
    .extend('turnOptions', ({ loaded, snapshotElf: elf, hosts }) => (io: ReturnType<typeof sinks>['io']) => guestOptions(loaded, elf, hosts(io), 'turns', { exactBudget: true }))
    .extend('whole', async ({ turnOptions }) => {
      const { out, io } = sinks();
      using session = await start(turnOptions(io));
      await drive(session);

      return text(out);
    })
    .extend('stepsOf', ({ turnOptions }) => async (size: number) => {
      const { out, io } = sinks();
      using session = await start(turnOptions(io));
      expect(stepped(session, size).kind).not.toBe('yield');

      return text(out);
    });

  turnOptionsTest('lets the two loops take turns before either is done', ({ whole }) => {
    expect([...whole].sort().join('')).toBe('a'.repeat(8) + 'b'.repeat(8));
    expect(whole).toContain('ab');
    expect(whole).toContain('ba');
  });

  turnOptionsTest('gives the same turns in steps of 7777 instructions as in one drive', async ({ stepsOf, whole }) => {
    expect(await stepsOf(7777)).toBe(whole);
  });

  turnOptionsTest('gives the same turns after a snapshot in the middle of a stretch is restored and stepped by 12345', async ({ turnOptions, loaded, whole, hosts }) => {
    const first = sinks();
    using session = await start(turnOptions(first.io));
    stepped(session, 20000, () => text(first.out).length >= 6);
    expect(text(first.out).length).toBeLessThan(16);   // the cut is in the middle
    const snapshot = session.snapshot();
    session.free();
    const rest = sinks(first.out);
    using restored = await restore({ ...loaded, host: hosts(rest.io), snapshot });
    expect(stepped(restored, 12345).kind).not.toBe('yield');
    restored.free();
    expect(text(rest.out)).toBe(whole);
  });
});

