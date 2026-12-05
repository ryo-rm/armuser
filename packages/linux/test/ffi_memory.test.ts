// @armuser/linux/ffi: the memory of the guest as the embedder reaches it: malloc and free, strings, a structure or an array copied in one call, the
// typed getters and setters, and the address that is not mapped.
import { beforeEach, describe, expect, test } from 'vitest';
import { ArmuserError } from '@armuser/linux';
import type { GuestMemory, GuestProcess, Library } from '@armuser/linux/ffi';
import { HOST_KINDS, LIB, fn, useFfiRoot } from './ffi_guest.ts';

const root = useFfiRoot();

// struct point { int x, y; double weight; long tag; } at a new block of the guest: 3, -4, 1.5, 100.
function point(mem: GuestMemory): number {
  const p = mem.malloc(24), bytes = new DataView(new ArrayBuffer(24));
  bytes.setInt32(0, 3, true); bytes.setInt32(4, -4, true); bytes.setFloat64(8, 1.5, true); bytes.setBigInt64(16, 100n, true);
  mem.write(p, bytes);
  return p;
}

describe.each(HOST_KINDS)('on the %s host', (kind) => {
  let guest: GuestProcess, lib: Library, mem: GuestMemory;
  beforeEach(async () => {
    guest = await root.open(kind);
    lib = guest.dlopen(LIB);
    mem = guest.memory;
  });

  describe('a string', () => {
    test('made by strdup has the bytes of its UTF-8 and a terminator', () => {
      expect(fn(lib, 'length', ['pointer'], 'usize')(mem.strdup('héllo'))).toBe(6);
    });

    test('is changed in place by the guest', () => {
      const text = mem.strdup('héllo');
      expect(fn(lib, 'reverse', ['pointer'], 'pointer')(text)).toBe(text);
      expect([...mem.getCStringBytes(text)].reverse()).toEqual([...Buffer.from('héllo')]);
    });

    test('longer than one read is read whole', () => {
      const long = 'x'.repeat(1000);
      expect(mem.getCString(mem.strdup(long))).toBe(long);
    });
  });

  describe('a structure', () => {
    test('is written whole, changed by the guest and read whole', () => {
      const p = point(mem);
      fn(lib, 'scale', ['pointer', 'i32'], 'void')(p, 2);
      const back = new DataView(mem.read(p, 24).buffer);
      expect([back.getInt32(0, true), back.getInt32(4, true), back.getFloat64(8, true), back.getBigInt64(16, true)]).toEqual([6, -8, 3, 102n]);
    });

    test('is read by the typed getters', () => {
      const p = point(mem);
      fn(lib, 'scale', ['pointer', 'i32'], 'void')(p, 2);
      expect([mem.getInt32(p), mem.getInt32(p + 4), mem.getFloat64(p + 8), mem.getBigInt64(p + 16), mem.getUint8(p), mem.getPointer(p + 16)]).toEqual([6, -8, 3, 102n, 6, 102]);
    });

    test('is written by the typed setters', () => {
      const p = point(mem);
      mem.setFloat64(p + 8, 0.5); mem.setBigUint64(p + 16, 7n); mem.setPointer(p, 2 ** 40 + 5);
      expect([mem.getPointer(p), mem.getFloat64(p + 8), mem.getBigUint64(p + 16)]).toEqual([2 ** 40 + 5, 0.5, 7n]);
      mem.setInt32(p + 4, 9);
      expect(mem.getInt32(p + 4)).toBe(9);
    });
  });

  test('an array is copied in one call and read back as the typed array asked for', () => {
    const values = Float64Array.of(1.5, 2.5, 3.5, 4.5), v = mem.malloc(values.byteLength);
    mem.write(v, values);
    expect(fn(lib, 'total', ['pointer', 'i64'], 'f64')(v, 4)).toBe(12);
    expect(mem.readArray(Float64Array, v, 4)).toEqual(values);
  });

  describe('an address that is not mapped', () => {
    test('is refused by a read with the address in the message', () => {
      expect(() => mem.read(16, 8)).toThrow(ArmuserError);
      expect(() => mem.read(16, 8)).toThrow(expect.objectContaining({ code: 'ERR_ARMUSER_UNMAPPED', message: expect.stringMatching(/guest address 0x10 is not mapped/) }));
    });

    test('is refused by a write', () => {
      expect(() => mem.write(16, Uint8Array.of(1))).toThrow(ArmuserError);
      expect(() => mem.write(16, Uint8Array.of(1))).toThrow(expect.objectContaining({ code: 'ERR_ARMUSER_UNMAPPED' }));
    });
  });

  describe('a symbol of a library', () => {
    test('that is a variable has its address', () => {
      expect(mem.getInt32(lib.dlsym('shared_data'))).toBe(1234);
    });

    test('that is missing has the address 0', () => {
      expect(lib.dlsym('no_such_symbol')).toBe(0);
    });

    test('that is missing is refused when a function of it is defined', () => {
      expect(() => fn(lib, 'no_such_symbol', [], 'void')).toThrow(/libffi_lib.so has no symbol no_such_symbol/);
    });
  });
});
