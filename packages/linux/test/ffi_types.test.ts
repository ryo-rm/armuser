// @armuser/linux/ffi: the types of arguments and results of a call of a library function: integers of every width, floating point, the stack, variadic functions
// and structures by value.
import { beforeEach, describe, expect, test } from 'vitest';
import type { GuestProcess, Library, Type } from '@armuser/linux/ffi';
import { HOST_KINDS, LIB, fn, useFfiRoot } from './ffi_guest.ts';

const root = useFfiRoot();

describe.each(HOST_KINDS)('on the %s host', (kind) => {
  let guest: GuestProcess, lib: Library;
  beforeEach(async () => {
    guest = await root.open(kind);
    lib = guest.dlopen(LIB);
  });

  describe('an integer argument and result', () => {
    test.each<[string, Type, string, number | bigint, number | bigint]>([
      ['i8', 'i8', 'i8_neg', -127, 127],
      ['i8', 'i8', 'i8_neg', 5, -5],
      ['u8', 'u8', 'u8_inc', 255, 0],
      ['i16', 'i16', 'i16_neg', 300, -300],
      ['u16', 'u16', 'u16_inc', 65535, 0],
      ['i32', 'i32', 'i32_neg', 2 ** 31 - 1, -(2 ** 31 - 1)],
      ['u32', 'u32', 'u32_inc', 2 ** 32 - 2, 2 ** 32 - 1],
      ['i64', 'i64', 'i64_neg', 2n ** 62n, -(2n ** 62n)],
      ['u64', 'u64', 'u64_inc', 2n ** 64n - 1n, 0n],
      ['u64', 'u64', 'u64_inc', 2n ** 63n, 2n ** 63n + 1n],
    ])('of type %s: %s(%s) is %s', (_name, type, symbol, argument, expected) => {
      expect(fn(lib, symbol, [type], type)(argument)).toBe(expected);
    });

    test('of a 64-bit type takes a Number and returns a BigInt', () => {
      expect(fn(lib, 'i64_neg', ['i64'], 'i64')(5)).toBe(-5n);
    });

    test('is seen by the callee with the width of its type, whatever the register held above it', () => {
      const widen = fn(lib, 'widen', ['i8', 'u8', 'i16', 'u16', 'i32', 'u32'], 'i64');
      expect(widen(-1, 0x1ff, -2, 0x1ffff, -3, 4)).toBe(BigInt(-1 + 255 - 2 + 65535 - 3 + 4));
    });

    test('of type bool is a boolean', () => {
      const both = fn(lib, 'both', ['bool', 'bool'], 'bool');
      expect([both(true, true), both(true, false)]).toEqual([true, false]);
    });

    test('of type usize and isize carries a size beyond 32 bits', () => {
      expect(fn(lib, 'size_twice', ['usize'], 'usize')(2 ** 40 + 1)).toBe(2 ** 41 + 2);
      expect(fn(lib, 'diff', ['isize', 'isize'], 'isize')(3, 2 ** 40)).toBe(3 - 2 ** 40);
    });
  });

  describe('a refused call', () => {
    test('of an argument of another type names the argument and the type expected', () => {
      expect(() => fn(lib, 'i32_neg', ['i32'], 'i32')('5' as unknown as number)).toThrow(/argument 0: a number was expected for i32/);
    });

    test('of a wrong number of arguments says how many were expected', () => {
      expect(() => fn(lib, 'i32_neg', ['i32'], 'i32')()).toThrow(/1 arguments were expected, 0 were given/);
    });

    test('leaves the guest usable', () => {
      const neg = fn(lib, 'i32_neg', ['i32'], 'i32');
      expect(() => neg('5' as unknown as number)).toThrow();
      expect(neg(1)).toBe(-1);
    });
  });

  describe('floating point and the stack', () => {
    test('floating point arguments go in the vector registers', () => {
      expect(fn(lib, 'mix', ['i32', 'f64', 'f32', 'i64', 'f32'], 'f64')(1, 2.5, 0.25, 4n, -0.75)).toBe(7);
      expect(fn(lib, 'half', ['f32'], 'f32')(1.5)).toBe(0.75);
    });

    test('arguments past the registers go on the stack', () => {
      expect(fn(lib, 'sum10', Array(10).fill('i64'), 'i64')(1, 2, 3, 4, 5, 6, 7, 8, 9, 10)).toBe(385n);
      const many = fn(lib, 'many', [...Array(8).fill('i64'), ...Array(8).fill('f64'), 'i8', 'f32', 'f64', 'i32'], 'f64');
      expect(many(1, 2, 3, 4, 5, 6, 7, 8, 0.5, 1.5, 2.5, 3.5, 4.5, 5.5, 6.5, 7.5, -100, 0.25, 1000.5, -7)).toBe(36 + 32 - 100 + 0.25 + 1000.5 - 7);
    });

    // A variadic function takes its arguments as any function of AArch64 Linux does: it is defined with the parameters of the call.
    test('a variadic function is defined with the parameters of the call', () => {
      expect(fn(lib, 'vsum', ['i32', 'i64', 'i64', 'i64'], 'i64')(3, 10, 20, 12)).toBe(42n);
      expect(fn(lib, 'vsum', ['i32', ...Array(9).fill('i64')], 'i64')(9, 1, 2, 3, 4, 5, 6, 7, 8, 9)).toBe(45n);
    });
  });

  describe('a structure by value', () => {
    const pair: Type = { struct: ['i32', 'i32'] };

    test('of two integers is its bytes in and out', () => {
      const swapped = fn(lib, 'swap', [pair], pair)(new Uint8Array(Int32Array.of(7, -9).buffer));
      expect([...new Int32Array(swapped.buffer)]).toEqual([-9, 7]);
    });

    test('of two words, among other arguments, is passed as its bytes', () => {
      const w = new DataView(new ArrayBuffer(16));
      w.setBigInt64(0, 1000n, true); w.setUint8(8, 200);
      expect(fn(lib, 'wide_sum', ['i64', { struct: ['i64', 'u8'] }, 'i32'], 'i64')(1, w, 30)).toBe(1231n);
    });

    test('given as bytes of another size is refused', () => {
      expect(() => fn(lib, 'swap', [pair], pair)(new Uint8Array(4))).toThrow(/argument 0: the bytes of the struct were expected/);
    });

    test.each<[string, Type[], Type, RegExp]>([
      ['a floating-point member', [{ struct: ['f64', 'f64'] }], 'void', /parameter 0: a struct with a floating-point member is not passed by value here: pass a pointer to it/],
      ['more than two words', [{ struct: ['i64', 'i64', 'i64'] }], 'void', /a struct of 24 bytes is not passed by value here/],
      ['a struct inside, as the result', [], { struct: ['i32', pair] } as unknown as Type, /result: a struct with a struct inside is not passed by value here/],
      ['a type that is none', ['int' as Type], 'void', /'int' is no type/],
    ])('with %s is refused by name when the function is defined', (_name, parameters, result, message) => {
      expect(() => fn(lib, 'swap', parameters, result)).toThrow(message);
    });
  });
});
