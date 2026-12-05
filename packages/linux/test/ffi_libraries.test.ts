// @armuser/linux/ffi: libraries the guest's dynamic linker loads (dependencies, thread-local storage, failure, the C library), errno, and a file of the host
// read inside a call.
import { beforeEach, describe, expect, test } from 'vitest';
import type { GuestProcess, Library } from '@armuser/linux/ffi';
import { HOST_KINDS, LIB, fn, useFfiRoot } from './ffi_guest.ts';

const root = useFfiRoot();

describe.each(HOST_KINDS)('on the %s host', (kind) => {
  let guest: GuestProcess, lib: Library;
  beforeEach(async () => {
    guest = await root.open(kind);
    lib = guest.dlopen(LIB);
  });

  describe('a library', () => {
    test('with a dependency is linked by the dynamic linker', () => {
      expect(fn(lib, 'via_dependency', [], 'i32')()).toBe(42);
    });

    test('keeps the storage of its thread between calls', () => {
      const bump = fn(lib, 'bump_thread_local', [], 'i64');
      expect([bump(), bump()]).toEqual([8n, 9n]);
    });

    test('opened twice is the same handle', () => {
      expect(guest.dlopen(LIB).handle).toBe(lib.handle);
    });

    test('opened with symbols defines their functions at once', () => {
      const again = guest.dlopen(LIB, { via_dependency: { parameters: [], result: 'i32' } });
      expect(again.symbols.via_dependency()).toBe(42);
    });

    test('that is not in the root fails with the text of dlerror', () => {
      expect(() => guest.dlopen('/usr/lib/libnone.so')).toThrow(/dlopen \/usr\/lib\/libnone.so: .*libnone/);
    });

    test('that is the program itself has the functions of the C library', () => {
      const strlen = guest.dlopen(null).function('strlen', { parameters: ['pointer'], result: 'usize' });
      expect(strlen(guest.memory.strdup('four'))).toBe(4);
    });
  });

  describe('errno', () => {
    test('is where the call left it', () => {
      expect(fn(lib, 'fail_with', ['i32'], 'i32')(34)).toBe(-1);
      expect(guest.errno).toBe(34);
    });

    test('is set by the embedder', () => {
      fn(lib, 'fail_with', ['i32'], 'i32')(34);
      guest.errno = 0;
      expect(guest.errno).toBe(0);
    });
  });

  test('the guest reads a file of the host inside a synchronous call', () => {
    const mem = guest.memory, name = mem.strdup('/hello.txt'), buf = mem.malloc(64);
    const n = fn(lib, 'first_bytes', ['pointer', 'pointer', 'isize'], 'isize')(name, buf, 64);
    expect(Buffer.from(mem.read(buf, n)).toString()).toBe('hello, guest\n');
  });

  test('a closed guest refuses dlopen with ERR_ARMUSER_STATE', () => {
    guest.close();
    expect(() => guest.dlopen(LIB)).toThrow(expect.objectContaining({ code: 'ERR_ARMUSER_STATE', message: expect.stringMatching(/the guest was closed/) }));
  });
});
