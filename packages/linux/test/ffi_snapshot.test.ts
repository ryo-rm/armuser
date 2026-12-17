// @armuser/linux/ffi: a snapshot of a guest process holds its libraries, and restore() refuses what is not such a snapshot.
import { describe, expect } from 'vitest';
import { ArmuserError } from '@armuser/linux';
import { type GuestSnapshot, type Library } from '@armuser/linux/ffi';
import { HOST_KINDS, LIB, fn } from './ffi_guest.ts';
import { ffiTest, ffiBase as base } from './fixtures.ts';

describe.each(HOST_KINDS)('on the %s host', (kind) => {
  const test = base;
  describe('restore of what is not a snapshot of a guest process', () => {
    test.for<[string, unknown]>([
      ['undefined', undefined],
      ['null', null],
      ['an empty object', {}],
      ['an object of format 0', { format: 0, guest: {} }],
    ])('%s is an ArmuserError of format', async ([_name, snapshot], { root }) => {
      await expect(root.restore(kind, snapshot as GuestSnapshot)).rejects.toThrow(expect.objectContaining({ code: 'ERR_ARMUSER_FORMAT' }));
      await expect(root.restore(kind, snapshot as GuestSnapshot)).rejects.toBeInstanceOf(ArmuserError);
    });
  });

  describe('a snapshot with a library open and a callback kept by the library', () => {
    const callKept = (g: Library, value: bigint) => fn(g, 'call_kept', ['i64'], 'i64')(value);
    const test = ffiTest(kind).extend('saved', ({ guest, lib }, { onCleanup }) => {
      const kept = guest.callback({ parameters: ['i64'], result: 'i64' }, (v: bigint) => v + 1n);
      onCleanup(() => kept.close());
      fn(lib, 'keep', ['pointer'], 'void')(kept.pointer);
      const before = [fn(lib, 'bump_thread_local', [], 'i64')(), callKept(lib, 1n)];
      const stepped = guest.step();
      const snapshot = guest.snapshot({ dropCodeCache: true });
      return { before, stepped, kept, snapshot, lib };
    });

    test('is taken with the library state at 8, the kept callback answering, and the guest waiting', ({ saved }) => {
      expect(saved.before).toEqual([8n, 2n]);
      expect(saved.stepped).toBe('wait');
    });

    test('leaves the guest going on after it is taken', ({ saved }) => {
      expect(callKept(saved.lib, 2n)).toBe(3n);
    });

    test('restores a guest that calls the library at once, with no file of it', async ({ root, saved }) => {
      using restored = await root.restore(kind, saved.snapshot);
      using lib = restored.dlopen(LIB);
      expect(fn(lib, 'via_dependency', [], 'i32')()).toBe(42);
    });

    test('restores the state of the library as it was taken', async ({ root, saved }) => {
      using restored = await root.restore(kind, saved.snapshot);
      using lib = restored.dlopen(LIB);
      expect(fn(lib, 'bump_thread_local', [], 'i64')()).toBe(9n);
    });

    test('restores a guest whose new callback takes no address the snapshot gave out', async ({ root, saved }) => {
      using restored = await root.restore(kind, saved.snapshot);
      using next = restored.callback({ parameters: [], result: 'void' }, () => {});
      expect(next.pointer).not.toBe(saved.kept.pointer);
    });

    test('restores a guest in which a callback made again at its address is the one the library calls', async ({ root, saved }) => {
      using restored = await root.restore(kind, saved.snapshot), again = restored.dlopen(LIB);
      using callback = restored.callback({ parameters: ['i64'], result: 'i64' }, (v: bigint) => v * 10n, { pointer: saved.kept.pointer });
      void callback;
      expect(callKept(again, 4n)).toBe(40n);
    });

    test('restores a guest in which a callback not made again is no callback: the call ends the guest by name', async ({ root, saved }) => {
      using restored = await root.restore(kind, saved.snapshot);
      expect(() => callKept(restored.dlopen(LIB), 4n)).toThrow(/where no callback is open/);
    });
  });
});
