// @armuser/linux/ffi: libraries the guest's dynamic linker loads (dependencies, thread-local storage, failure, the C library), errno, and a file of the host
// read inside a call.
import { describe, expect } from 'vitest';
import { HOST_KINDS, LIB, fn } from './ffi_guest.ts';
import { ffiTest, ffiBase as base } from './fixtures.ts';

describe.each(HOST_KINDS)('on the %s host', (kind) => {
  const test = ffiTest(kind);

  describe('a library', () => {
    test('with a dependency is linked by the dynamic linker', ({ lib }) => {
      expect(fn(lib, 'via_dependency', [], 'i32')()).toBe(42);
    });

    test('keeps the storage of its thread between calls', ({ lib }) => {
      const bump = fn(lib, 'bump_thread_local', [], 'i64');
      expect([bump(), bump()]).toEqual([8n, 9n]);
    });

    test('opened twice is the same handle', ({ guest, lib }) => {
      using again = guest.dlopen(LIB);
      expect(again.handle).toBe(lib.handle);
    });

    test('opened with symbols defines their functions at once', ({ guest }) => {
      using again = guest.dlopen(LIB, { via_dependency: { parameters: [], result: 'i32' } });
      expect(again.symbols.via_dependency()).toBe(42);
    });

    test('that is not in the root fails with the text of dlerror', ({ guest }) => {
      expect(() => guest.dlopen('/usr/lib/libnone.so')).toThrow(/dlopen \/usr\/lib\/libnone.so: .*libnone/);
    });

    test('that is the program itself has the functions of the C library', ({ guest }) => {
      using program = guest.dlopen(null);
      const strlen = program.function('strlen', { parameters: ['pointer'], result: 'usize' });
      expect(strlen(guest.memory.strdup('four'))).toBe(4);
    });
  });

  describe('errno', () => {
    test('is where the call left it', ({ guest, lib }) => {
      expect(fn(lib, 'fail_with', ['i32'], 'i32')(34)).toBe(-1);
      expect(guest.errno).toBe(34);
    });

    test('is set by the embedder', ({ guest, lib }) => {
      fn(lib, 'fail_with', ['i32'], 'i32')(34);
      guest.errno = 0;
      expect(guest.errno).toBe(0);
    });
  });

  test('the guest reads a file of the host inside a synchronous call', ({ guest, lib }) => {
    const mem = guest.memory, name = mem.strdup('/hello.txt'), buf = mem.malloc(64);
    const n = fn(lib, 'first_bytes', ['pointer', 'pointer', 'isize'], 'isize')(name, buf, 64);
    expect(Buffer.from(mem.read(buf, n)).toString()).toBe('hello, guest\n');
  });

  test('a closed guest refuses dlopen with ERR_ARMUSER_STATE', ({ guest }) => {
    guest.close();
    expect(() => guest.dlopen(LIB)).toThrow(expect.objectContaining({ code: 'ERR_ARMUSER_STATE', message: expect.stringMatching(/the guest was closed/) }));
  });
});

base('using releases guest handles in reverse order', async ({ root }) => {
  const guest = await root.open('memory');
  {
    using process = guest;
    const lib = process.dlopen(LIB);
    {
      using library = lib;
      expect(library.path).toBe(LIB);
    }
    expect(guest.snapshot().guest.libraries.map(([path]) => path)).not.toContain(LIB);
    lib[Symbol.dispose]();
    lib.close();
    const callback = process.callback({ parameters: [], result: 'void' }, () => {});
    {
      using registered = callback;
      expect(registered.pointer).toBe(callback.pointer);
    }
    using next = process.callback({ parameters: [], result: 'void' }, () => {});
    expect(next.pointer).toBe(callback.pointer);
    callback[Symbol.dispose]();
    callback.close();
  }
  expect(() => guest.dlopen(LIB)).toThrow(expect.objectContaining({ code: 'ERR_ARMUSER_STATE' }));
  guest[Symbol.dispose]();
  guest.close();
});
