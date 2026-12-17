// @armuser/linux/ffi: what ends the guest (a fault, an exit, a call that does not return, an exception of a callback, a host that cannot answer in a call), and
// that every later call then throws the same error.
import { describe, expect } from 'vitest';
import { FETCH_FIRST } from '@armuser/linux';
import { GuestEnded, type GuestProcess, type Library, type StartOptions } from '@armuser/linux/ffi';
import { HOST_KINDS, LIB, fn } from './ffi_guest.ts';
import { ffiBase as base } from './fixtures.ts';

const unary = { parameters: ['i64' as const], result: 'i64' as const };
const BUDGET = 1 << 22;
const limit = `the call reached its limit of ${BUDGET} instructions`;

describe.each(HOST_KINDS)('on the %s host', (kind) => {
  const apply = (lib: Library) => fn(lib, 'apply', ['pointer', 'i64'], 'i64');

  describe('a guest that ends', () => {
    type Row = [name: string, options: Partial<StartOptions>, call: (lib: Library, guest: GuestProcess) => unknown, ended: (e: unknown) => void];
    const row = (name: string, options: Partial<StartOptions>, call: Row[2], ended: Row[3]): Row => [name, options, call, ended];
    const callbackThatThrows = (guest: GuestProcess, error: Error) => guest.callback(unary, () => { throw error; });
    const endedWith = (message: string | RegExp) => (e: unknown) => {
      expect(e).toBeInstanceOf(GuestEnded);
      expect((e as GuestEnded).message).toMatch(message);
    };

    base.for<Row>([
      row('by a fault', {}, (lib) => fn(lib, 'crash', [], 'i64')(), (e) => {
        expect(e).toBeInstanceOf(GuestEnded);
        expect((e as GuestEnded).message).toMatch(/the guest stopped during a call: .*killed by signal 11/);
        expect((e as GuestEnded).stop).toMatch(/signal 11/);
        expect((e as GuestEnded).status).toBeNull();
      }),
      row('by an exit', {}, (lib) => fn(lib, 'quit', ['i32'], 'void')(3), (e) => {
        expect(e).toBeInstanceOf(GuestEnded);
        expect((e as GuestEnded).message).toBe('the guest exited with status 3 during a call');
        expect((e as GuestEnded).status).toBe(3);
        expect((e as GuestEnded).stop).toBeNull();
      }),
      row('by a call that does not return, past the budget', { budget: BUDGET }, (lib) => fn(lib, 'spin', [], 'i64')(), endedWith(limit)),
      row('by a call that keeps calling a callback, past the budget', { budget: BUDGET }, (lib, guest) => {
        using callback = guest.callback(unary, (v: bigint) => v);
        return fn(lib, 'spin_calls', ['pointer'], 'i64')(callback.pointer);
      }, endedWith(limit)),
      // Each call of the host comes after about 2^20 instructions: a budget of 2^22 ends the call after a few of them, not after 2^22 / 1024.
      row('by a budget that the calls of the host count against', { budget: BUDGET }, (lib, guest) => {
        let calls = 0;
        using f = guest.callback(unary, (v: bigint) => { if (++calls > 16) throw new RangeError(`${calls} calls of the host within the budget`); return v; });
        return fn(lib, 'spin_then_call', ['pointer', 'i64'], 'i64')(f.pointer, 1n << 18n);
      }, endedWith(limit)),
      row('by a callback that throws, which is the exception the caller gets', {}, (lib, guest) => {
        using callback = callbackThatThrows(guest, new RangeError('mine'));
        return apply(lib)(callback.pointer, 1n);
      }, (e) => {
        expect(e).toBeInstanceOf(RangeError);
        expect((e as Error).message).toBe('mine');
      }),
      // The inner call ends the guest and the outer callback swallows the exception: the outer call must still throw, not return a result.
      row('by a callback of which an outer callback swallows the exception', {}, (lib, guest) => {
        using inner = callbackThatThrows(guest, new RangeError('inner'));
        using outer = guest.callback(unary, () => { try { apply(lib)(inner.pointer, 1n); } catch { } return 0n; });
        return apply(lib)(outer.pointer, 1n);
      }, endedWith(/a callback threw/)),
      row('by a call to a callback that was closed', {}, (lib, guest) => {
        using closed = guest.callback(unary, (v: bigint) => v);
        closed.close();
        return apply(lib)(closed.pointer, 1n);
      }, endedWith(/the guest called 0x800000000100, where no callback is open/)),
    ])('%s throws, and every later call throws the same error', async ([_name, options, call, ended], { root }) => {
      using guest = await root.open(kind, options);
      const lib = guest.dlopen(LIB), neg = fn(lib, 'i32_neg', ['i32'], 'i32');
      expect(neg(1)).toBe(-1);
      let thrown: unknown;
      try { call(lib, guest); } catch (e) { thrown = e; }
      ended(thrown);
      expect(guest.ended).toBeInstanceOf(GuestEnded);
      expect(() => neg(1)).toThrow(guest.ended!);
      expect(() => guest.dlopen(LIB)).toThrow(guest.ended!);
    });
  });

  // A call cannot fetch (linux.h, "Fetch"): the frames of the call are on the guest's stack, and the round that brings the contents is drive's. A host that
  // answers FETCH_FIRST inside a call ends the guest by name, and the message says what was wanted.
  describe('a host that answers fetch-first inside a call', () => {
    const test = base.extend('attempt', async ({ root }, { onCleanup }) => {
      const host = root.host(kind), read = host.read;
      const fetching = { on: false };
      host.read = function (this: unknown, fd: number, buf: Uint8Array) { return fetching.on && fd > 2 ? FETCH_FIRST : read.call(this, fd, buf); };
      const guest = await root.openOn(host);
      onCleanup(() => guest.close());
      const mem = guest.memory, name = mem.strdup('/hello.txt'), buf = mem.malloc(64);
      const firstBytes = fn(guest.dlopen(LIB), 'first_bytes', ['pointer', 'pointer', 'isize'], 'isize');
      const first = () => firstBytes(name, buf, 64);
      fetching.on = true;
      return { first, guest };
    });

    test('ends the guest by name, and the message says what was wanted', ({ attempt }) => {
      expect(() => attempt.first()).toThrow(GuestEnded);
      expect(() => attempt.first()).toThrow(/needs contents that are not at hand \(\d+ bytes at 0 of \/hello\.txt\): a call fetches nothing/);
    });

    test('makes every later call say so', ({ attempt }) => {
      expect(() => attempt.first()).toThrow(GuestEnded);
      expect(() => attempt.first()).toThrow(attempt.guest.ended!);
    });
  });
});
