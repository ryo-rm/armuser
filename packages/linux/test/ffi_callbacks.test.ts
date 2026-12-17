// @armuser/linux/ffi: a callback is a function pointer of the guest that runs a JavaScript function.
import { describe, expect } from 'vitest';
import type { Definition } from '@armuser/linux/ffi';
import { HOST_KINDS, fn } from './ffi_guest.ts';
import { ffiTest } from './fixtures.ts';

const unary: Definition = { parameters: ['i64'], result: 'i64' };

describe.each(HOST_KINDS)('on the %s host', (kind) => {
  const test = ffiTest(kind);

  describe('a callback', () => {
    test('is called by the guest with its declared arguments and its result goes back', ({ guest, lib }) => {
      using twice = guest.callback(unary, (v: bigint) => 2n * v);
      expect(fn(lib, 'apply', ['pointer', 'i64'], 'i64')(twice.pointer, 20n)).toBe(41n);
    });

    // JavaScript calls the guest, which calls JavaScript, three times over: each level adds what it saw.
    test('may call the guest again, to any depth, and callDepth says how deep', ({ guest, lib }) => {
      const apply = fn(lib, 'apply', ['pointer', 'i64'], 'i64'), depths: number[] = [];
      using third = guest.callback(unary, (v: bigint) => { depths.push(guest.callDepth); return v + 100n; });
      using second = guest.callback(unary, (v: bigint) => apply(third.pointer, v + 10n));
      using first = guest.callback(unary, (v: bigint) => apply(second.pointer, v + 1n));
      expect(apply(first.pointer, 0n)).toBe(114n);
      expect(depths).toEqual([3]);
      expect(guest.callDepth).toBe(0);
    });

    test('takes an integer in every register of both classes, and what is past them from the stack', ({ guest, lib }) => {
      const seen: unknown[][] = [];
      using all = guest.callback({ parameters: [...Array(9).fill('i64'), ...Array(9).fill('f64'), 'f32', 'u8'], result: 'f64' }, (...args: unknown[]) => { seen.push(args); return 0.5; });
      expect(fn(lib, 'apply_many', ['pointer', 'i32'], 'f64')(all.pointer, 3)).toBe(1.5);
      expect(seen).toEqual([[1n, 2n, 3n, 4n, 5n, 6n, 7n, 8n, 9n, 0.5, 1.5, 2.5, 3.5, 4.5, 5.5, 6.5, 7.5, 8.5, 0.25, 200]]);
    });

    test('has its address made again for the next callback after close', ({ guest, lib }) => {
      using twice = guest.callback(unary, (v: bigint) => 2n * v);
      const at = twice.pointer;
      twice.close();
      using again = guest.callback(unary, (v: bigint) => -v);
      expect(again.pointer).toBe(at);
      expect(fn(lib, 'apply', ['pointer', 'i64'], 'i64')(again.pointer, 5n)).toBe(-4n);
    });

    test('leaves no calling thread outside a call', ({ guest, lib }) => {
      using cb = guest.callback(unary, (v: bigint) => v);
      fn(lib, 'apply', ['pointer', 'i64'], 'i64')(cb.pointer, 1n);
      expect(guest.callingTid).toBe(0);
    });
  });
});
