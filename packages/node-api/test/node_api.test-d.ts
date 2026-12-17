// What an embedder writes against a Node add-on built for arm64 Linux with musl: the root holds libnode_api.so at NODE_API_LIBRARY.
import { describe, expectTypeOf, test } from 'vitest';
import type { Host } from '@armuser/linux';
import { NODE_API_LIBRARY, NodeApiFatalError, NodeApiUnimplemented, SNAPSHOT_FORMAT, restore, start, type NodeApiGuest, type NodeApiSnapshot } from '@armuser/node-api';

declare const bytes: Uint8Array<ArrayBuffer>;
declare const standIn: Uint8Array;
declare const host: Host;
declare const guest: NodeApiGuest;

describe('start', () => {
  test('promises a guest, from the stand-in program and the module, with a trace and a handler of uncaught errors', () => {
    expectTypeOf(start({ module: bytes, elf: standIn, host, trace: (name: string, status: number) => void [name, status], onUncaught: null })).resolves.toEqualTypeOf<NodeApiGuest>();
  });
});

describe('a guest', () => {
  test('loads an add-on, and requires it as require() would', () => {
    expectTypeOf(guest.load('/addon.node')).toBeVoid();
    expectTypeOf(guest.require).returns.toBeAny();
  });

  test('pumps what is pending', async () => {
    if (guest.pending()) await guest.pump({ timeoutMs: 1000 });
  });

  test('has a snapshot, which restore takes', async () => {
    const snapshot = guest.snapshot({ dropCodeCache: true });
    expectTypeOf(snapshot).toEqualTypeOf<NodeApiSnapshot>();
    expectTypeOf(snapshot.format).toExtend<typeof SNAPSHOT_FORMAT>();
    expectTypeOf(restore({ module: bytes, host, snapshot })).resolves.toEqualTypeOf<NodeApiGuest>();
  });

  test('closes, and has the process of the guest underneath', () => {
    expectTypeOf(guest.guest.pid).toBeNumber();
    expectTypeOf(guest.close()).toBeVoid();
  });
});

describe('the names of the package', () => {
  test('are the library of the root and the errors of the layer', () => {
    expectTypeOf<typeof NODE_API_LIBRARY>().toEqualTypeOf<'/usr/lib/libnode_api.so'>();
    expectTypeOf<NodeApiUnimplemented>().toExtend<Error>();
    expectTypeOf<NodeApiFatalError>().toExtend<Error>();
  });
});

test('supports synchronous disposal', () => {
  expectTypeOf<NodeApiGuest>().toExtend<Disposable>();
});
