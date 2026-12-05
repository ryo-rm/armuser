// @armuser/linux/ffi: a snapshot of a guest process holds its libraries, and restore() refuses what is not such a snapshot.
import { beforeEach, describe, expect, test } from 'vitest';
import { ArmuserError } from '@armuser/linux';
import { type Callback, type GuestProcess, type GuestSnapshot, type Library } from '@armuser/linux/ffi';
import { HOST_KINDS, LIB, fn, useFfiRoot } from './ffi_guest.ts';

const root = useFfiRoot();

describe.each(HOST_KINDS)('on the %s host', (kind) => {
  describe('restore of what is not a snapshot of a guest process', () => {
    test.each<[string, unknown]>([
      ['undefined', undefined],
      ['null', null],
      ['an empty object', {}],
      ['an object of format 0', { format: 0, guest: {} }],
    ])('%s is an ArmuserError of format', async (_name, snapshot) => {
      await expect(root.restore(kind, snapshot as GuestSnapshot)).rejects.toThrow(expect.objectContaining({ code: 'ERR_ARMUSER_FORMAT' }));
      await expect(root.restore(kind, snapshot as GuestSnapshot)).rejects.toBeInstanceOf(ArmuserError);
    });
  });

  describe('a snapshot with a library open and a callback kept by the library', () => {
    let guest: GuestProcess, lib: Library, kept: Callback, snapshot: GuestSnapshot, before: [bigint, bigint], stepped: string;
    const callKept = (g: Library, value: bigint) => fn(g, 'call_kept', ['i64'], 'i64')(value);
    beforeEach(async () => {
      guest = await root.open(kind);
      lib = guest.dlopen(LIB);
      kept = guest.callback({ parameters: ['i64'], result: 'i64' }, (v: bigint) => v + 1n);
      fn(lib, 'keep', ['pointer'], 'void')(kept.pointer);
      before = [fn(lib, 'bump_thread_local', [], 'i64')(), callKept(lib, 1n)];
      stepped = guest.step();   // the snapshot is taken with the stand-in's thread held, as step() leaves it
      snapshot = guest.snapshot({ dropCodeCache: true });
    });

    test('is taken with the library state at 8, the kept callback answering, and the guest waiting', () => {
      expect(before).toEqual([8n, 2n]);
      expect(stepped).toBe('wait');
    });

    test('leaves the guest going on after it is taken', () => {
      expect(callKept(lib, 2n)).toBe(3n);
    });

    test('restores a guest that calls the library at once, with no file of it', async () => {
      const restored = await root.restore(kind, snapshot);
      expect(fn(restored.dlopen(LIB), 'via_dependency', [], 'i32')()).toBe(42);
    });

    test('restores the state of the library as it was taken', async () => {
      const restored = await root.restore(kind, snapshot);
      expect(fn(restored.dlopen(LIB), 'bump_thread_local', [], 'i64')()).toBe(9n);
    });

    test('restores a guest whose new callback takes no address the snapshot gave out', async () => {
      const restored = await root.restore(kind, snapshot);
      expect(restored.callback({ parameters: [], result: 'void' }, () => {}).pointer).not.toBe(kept.pointer);
    });

    test('restores a guest in which a callback made again at its address is the one the library calls', async () => {
      const restored = await root.restore(kind, snapshot), again = restored.dlopen(LIB);
      restored.callback({ parameters: ['i64'], result: 'i64' }, (v: bigint) => v * 10n, { pointer: kept.pointer });
      expect(callKept(again, 4n)).toBe(40n);
    });

    test('restores a guest in which a callback not made again is no callback: the call ends the guest by name', async () => {
      const restored = await root.restore(kind, snapshot);
      expect(() => callKept(restored.dlopen(LIB), 4n)).toThrow(/where no callback is open/);
    });
  });
});
