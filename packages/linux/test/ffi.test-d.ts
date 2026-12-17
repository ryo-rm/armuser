// What an embedder writes against a shared library of the guest called through @armuser/linux/ffi: the stand-in program is the package's, the root is the files of the host.
import { describe, expectTypeOf, test } from 'vitest';
import type { Host } from '@armuser/linux';
import { GuestEnded, SNAPSHOT_FORMAT, restore, start, type Callback, type Definition, type GuestFunction, type GuestProcess, type GuestSnapshot, type Library } from '@armuser/linux/ffi';

declare const bytes: Uint8Array<ArrayBuffer>;
declare const standIn: Uint8Array;
declare const host: Host;
declare const guest: GuestProcess;
declare const lib: Library;

test('start promises a guest process, from the stand-in program and the module', () => {
  expectTypeOf(start({ module: bytes, elf: standIn, host, env: ['LD_LIBRARY_PATH=/opt/lib'], memoryBytes: 32 << 20, budget: 1e9 })).resolves.toEqualTypeOf<GuestProcess>();
});

describe('a guest process', () => {
  test('opens a library with the functions it takes, and reads the symbols as functions', () => {
    const opened = guest.dlopen('/usr/lib/libz.so.1', { crc32: { parameters: ['usize', 'pointer', 'u32'], result: 'usize' } }, { global: true });
    expectTypeOf(opened.symbols).toEqualTypeOf<Record<string, GuestFunction>>();
    expectTypeOf(opened.path).toEqualTypeOf<string | null>();
  });

  test('has memory that is read, written and allocated by address', () => {
    const at = guest.memory.strdup('text');
    expectTypeOf(at).toBeNumber();
    expectTypeOf(guest.memory.readArray(BigUint64Array, at, 1)).toExtend<BigUint64Array>();
    expectTypeOf(guest.memory.getInt32(at)).toBeNumber();
    guest.memory.write(at, new BigUint64Array(1));
    guest.memory.setPointer(at, guest.memory.getPointer(at) + guest.memory.getInt32(at));
    guest.memory.free(at);
  });

  test('has callbacks that the guest calls, with a pointer to give it', () => {
    const unary: Definition = { parameters: ['i64'], result: 'i64' };
    const callback = guest.callback(unary, (v: bigint) => v + 1n, { pointer: undefined });
    expectTypeOf(callback).toEqualTypeOf<Callback>();
    expectTypeOf(guest.function(lib.dlsym('apply'), { parameters: ['pointer', { struct: ['i32', 'i32'] }], result: 'i64' })).toEqualTypeOf<GuestFunction>();
    expectTypeOf(callback.pointer).toBeNumber();
    callback.close();
  });

  test('has functions that a library defines, asynchronous ones included', () => {
    expectTypeOf(lib.function('wait', { parameters: ['i64'], result: 'i64', async: true })).toEqualTypeOf<GuestFunction>();
  });

  test('close without a result, on a library and on a guest process', () => {
    expectTypeOf(lib.close()).toBeVoid();
    expectTypeOf(guest.close()).toBeVoid();
  });

  test('steps, and says for how long it waits', () => {
    if (guest.step(1 << 20) === 'wait') expectTypeOf(guest.timeoutNs()).toEqualTypeOf<number | null>();
  });

  test('has a snapshot, which restore takes', async () => {
    const snapshot = guest.snapshot({ dropCodeCache: true });
    expectTypeOf(snapshot).toEqualTypeOf<GuestSnapshot>();
    expectTypeOf(snapshot.format).toExtend<typeof SNAPSHOT_FORMAT>();
    const restored = await restore({ module: bytes, host, snapshot });
    expectTypeOf(restored).toEqualTypeOf<GuestProcess>();
    expectTypeOf(restored.ended).toEqualTypeOf<GuestEnded | null>();
    expectTypeOf<GuestEnded>().toHaveProperty('status');
    expectTypeOf<GuestEnded>().toHaveProperty('stop');
  });

  test('has the errno and the ids of the call in progress', () => {
    expectTypeOf([guest.errno, guest.callDepth, guest.callingTid, guest.pid, guest.tid, lib.handle]).items.toBeNumber();
  });
});

test('supports synchronous disposal', () => {
  expectTypeOf<Callback>().toExtend<Disposable>();
  expectTypeOf<Library>().toExtend<Disposable>();
  expectTypeOf<GuestProcess>().toExtend<Disposable>();
});
