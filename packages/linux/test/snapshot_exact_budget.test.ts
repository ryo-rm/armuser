// exactBudget (include/armuser/linux.h, armu_linux_config.exact_budget) is state of the run, so a snapshot keeps it: a child and its parent, in the program
// `turns` of guests/snapshot.c, write a letter each after each of eight rounds of different lengths, and the order of the letters tells where every turn ended.
import { beforeAll, describe, expect, test } from 'vitest';
import { drive, restore, start, type Session } from '@armuser/linux';
import { HOST_KINDS, hostFactory } from '../../../tests/support/hosts.ts';
import { buildGuest, guestOptions, loadShipped, sinks, text, type Loaded } from './snapshot_run.ts';

let loaded: Loaded;
let elf: Buffer;
beforeAll(async () => {
  loaded = await loadShipped();
  elf = buildGuest();
});

// Steps by `size` until the run ends or `stop` says the cut is here.
function stepped(session: Session, size: number, stop?: () => boolean) {
  for (let steps = 0; steps < 1000000; steps++) {
    const r = session.step(size);
    if (r.kind !== 'yield' || stop?.()) return r;
  }
  throw new Error('the run did not end');
}

describe.each(HOST_KINDS)('on the %s host', (kind) => {
  const hosts = hostFactory(kind);
  const turnOptions = (io: ReturnType<typeof sinks>['io']) => guestOptions(loaded, elf, hosts(io), 'turns', { exactBudget: true });
  // The letters of a run that a single drive takes to its end.
  const driven = async () => {
    const { out, io } = sinks();
    const session = await start(turnOptions(io));
    await drive(session);
    session.free();
    return text(out);
  };
  const stepsOf = async (size: number) => {
    const { out, io } = sinks();
    const session = await start(turnOptions(io));
    expect(stepped(session, size).kind).not.toBe('yield');
    session.free();
    return text(out);
  };

  let whole: string;
  beforeAll(async () => { whole = await driven(); });

  test('lets the two loops take turns before either is done', () => {
    expect([...whole].sort().join('')).toBe('a'.repeat(8) + 'b'.repeat(8));
    expect(whole).toContain('ab');
    expect(whole).toContain('ba');
  });

  test('gives the same turns in steps of 7777 instructions as in one drive', async () => {
    expect(await stepsOf(7777)).toBe(whole);
  });

  test('gives the same turns after a snapshot in the middle of a stretch is restored and stepped by 12345', async () => {
    const first = sinks();
    const session = await start(turnOptions(first.io));
    stepped(session, 20000, () => text(first.out).length >= 6);
    expect(text(first.out).length).toBeLessThan(16);   // the cut is in the middle
    const snapshot = session.snapshot();
    session.free();
    const rest = sinks(first.out);
    const restored = await restore({ ...loaded, host: hosts(rest.io), snapshot });
    expect(stepped(restored, 12345).kind).not.toBe('yield');
    restored.free();
    expect(text(rest.out)).toBe(whole);
  });
});

