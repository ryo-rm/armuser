// @armuser/linux/ffi: the threads of a library run during calls and in step(), and at no other time; a call that must wait is async.
import { beforeEach, describe, expect, test } from 'vitest';
import { GuestEnded, type GuestProcess, type Library } from '@armuser/linux/ffi';
import { HOST_KINDS, LIB, fn, useFfiRoot } from './ffi_guest.ts';

const root = useFfiRoot();
const MAX_STEPS = 1000;

// Steps the guest until the condition holds; a guest that never gets there fails the test after MAX_STEPS steps, not at a timeout.
function stepUntil(guest: GuestProcess, done: () => boolean, budget: number): void {
  for (let i = 0; i < MAX_STEPS && !done(); i++) guest.step(budget);
  expect(done()).toBe(true);
}

describe.each(HOST_KINDS)('on the %s host', (kind) => {
  let guest: GuestProcess, lib: Library, address: number;
  // The address is looked up once, before a thread runs: dlsym is a call of the guest, and a call may give another thread a turn.
  const counter = () => guest.memory.getBigInt64(address);

  describe('the threads of a library', () => {
    beforeEach(async () => {
      guest = await root.open(kind);
      lib = guest.dlopen(LIB);
      address = lib.dlsym('counter');
    });

    test('wait for the embedder when no thread runs, with no deadline', () => {
      expect(guest.step()).toBe('wait');
      expect(guest.timeoutNs()).toBeNull();
    });

    test('do not run between two calls', async () => {
      fn(lib, 'start_counter', [], 'i32')();
      const before = counter();
      await new Promise((resolve) => setImmediate(resolve));
      expect(counter()).toBe(before);
    });

    test('run in step()', () => {
      fn(lib, 'start_counter', [], 'i32')();
      const before = counter();
      expect(guest.step(1 << 20)).toBe('yield');
      expect(counter()).toBeGreaterThan(before);
    });

    test('are seen by an ordinary call at the count step() reached', () => {
      fn(lib, 'start_counter', [], 'i32')();
      guest.step(1 << 20);
      const stepped = counter();
      expect(fn(lib, 'read_counter', [], 'i64')()).toBe(counter());
      expect(counter()).toBe(stepped + 1n);
    });

    // A call runs on its own thread: the layer gives another thread a turn when that thread gives its turn up (sched_yield, a wait) and not otherwise.
    test('get a turn for each turn a call gives up', () => {
      fn(lib, 'start_counter', [], 'i32')();
      guest.step(1 << 20);
      const before = counter();
      expect(fn(lib, 'raise_flag', ['i64'], 'i64')(100n)).toBe(100n);
      expect(counter() - before).toBeGreaterThanOrEqual(100n);
    });

    test('get no turn in a call that never gives its own up', () => {
      const neg = fn(lib, 'i64_neg', ['i64'], 'i64');
      fn(lib, 'start_counter', [], 'i32')();
      guest.step(1 << 20);
      const stepped = counter();
      neg(1n);
      expect(counter()).toBe(stepped + 1n);   // the budget of 2^20 cut a turn short: the first call runs it to its end
      neg(2n);
      neg(3n);
      expect(counter()).toBe(stepped + 1n);
    });

    // The call that joins the thread runs it to its end: the result is the last value it counted, and nothing of it is left to run.
    test('run in the steps of a call that waits for them', () => {
      fn(lib, 'start_counter', [], 'i32')();
      guest.step(1 << 20);
      const stepped = counter();
      const result = fn(lib, 'stop_counter', [], 'i64')();
      expect(result).toBe(counter());
      expect(result).toBeGreaterThan(stepped);
      expect(guest.step()).toBe('wait');
      expect(counter()).toBe(result);
    });

    test('call a callback, which is answered in step() and calls the guest on that thread', () => {
      const seen: [boolean, bigint][] = [], neg = fn(lib, 'i64_neg', ['i64'], 'i64');
      const cb = guest.callback({ parameters: ['i64'], result: 'i64' }, (v: bigint) => { seen.push([guest.callingTid !== guest.tid && guest.callingTid !== 0, v]); return neg(v) - 1n; });
      expect(fn(lib, 'start_caller', ['pointer', 'i64'], 'i32')(cb.pointer, 20)).toBe(0);
      stepUntil(guest, () => seen.length > 0, 1 << 16);
      expect(seen).toEqual([[true, 20n]]);
      guest.step();
      expect(fn(lib, 'caller_result', [], 'i64')()).toBe(-21n);
    });

    // The stand-in's thread returns from its call while the other thread is inside a call that its callback made: the result waits for that call.
    test('that is inside a call made by a callback delay the return of the call that started it', () => {
      const raise = fn(lib, 'raise_flag', ['i64'], 'i64'), order: string[] = [];
      const relayed = guest.callback({ parameters: ['i64'], result: 'i64' }, (v: bigint) => { const r = raise(v); order.push('the call of the callback returned'); return r; });
      expect(fn(lib, 'relay', ['pointer', 'i64'], 'i64')(relayed.pointer, 500n)).toBe(5n);
      order.push('relay returned');
      expect(order).toEqual(['the call of the callback returned', 'relay returned']);
      let r: string | undefined;
      for (let i = 0; i < MAX_STEPS && (r = guest.step(1 << 24)) !== 'wait'; i++);
      expect(r).toBe('wait');
      expect(fn(lib, 'caller_result', [], 'i64')()).toBe(500n);
    });
  });

  describe('an async call', () => {
    // A host that does not sleep inside a step: the Node host for a millisecond or more, the memory host when it is told so.
    beforeEach(async () => {
      guest = await root.open(kind, {}, true);
      lib = guest.dlopen(LIB);
    });

    test('that must wait returns a promise that resolves with its result', async () => {
      const pending = fn(lib, 'nap', ['i64'], 'i64', { async: true })(5_000_000n);
      expect(pending).toBeInstanceOf(Promise);
      await expect(pending).resolves.toBe(0n);
    });

    test('refuses another call while it is in progress with ERR_ARMUSER_BUSY', async () => {
      const pending = fn(lib, 'nap', ['i64'], 'i64', { async: true })(5_000_000n);
      expect(() => fn(lib, 'i64_neg', ['i64'], 'i64')(1n)).toThrow(expect.objectContaining({ code: 'ERR_ARMUSER_BUSY', message: expect.stringMatching(/an async call of the guest is in progress/) }));
      await pending;
    });

    test('leaves the guest usable once it has resolved', async () => {
      await fn(lib, 'nap', ['i64'], 'i64', { async: true })(5_000_000n);
      expect(fn(lib, 'i64_neg', ['i64'], 'i64')(1n)).toBe(-1n);
    });

    test('is what a call needs when it waits: a synchronous one ends the guest by name', () => {
      const nap = () => fn(lib, 'nap', ['i64'], 'i64')(5_000_000n);
      expect(nap).toThrow(GuestEnded);
      expect(nap).toThrow(/the guest waits \d+ ns in a synchronous call: define the function with async: true/);
      expect(guest.ended).toBeInstanceOf(GuestEnded);
      expect(() => fn(lib, 'i64_neg', ['i64'], 'i64')(1n)).toThrow(guest.ended!);
    });
  });
});
