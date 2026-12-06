// @armuser/node-api itself: the smallest add-on (guests/addon.c) loaded into a guest and called from JavaScript, and the contracts of the entry: registrations, the errors
// that end the guest, threads and pump(), and snapshots. The node_api_tests_build fixture builds the add-on for AArch64 Linux with musl.
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterAll, afterEach, beforeAll, beforeEach, describe, expect, test, vi } from 'vitest';
import { loadAddon, NodeApiUnimplemented, restore, start, unloadAddon, type NodeApiGuest, type NodeApiSnapshot } from '@armuser/node-api';
import { restore as restoreSession } from '@armuser/linux';
import * as ffi from '@armuser/linux/ffi';
import { moduleFingerprint } from '@armuser/linux/fingerprint';
import { built } from '../../../tests/support/built.ts';
import { HOST_KINDS, hostFactory } from '../../../tests/support/hosts.ts';
import { shippedModule } from '../../linux/test/module.ts';
import { muslRoot } from './sysroot.ts';

const work = fs.mkdtempSync(path.join(os.tmpdir(), 'armuser-node-api-entry-'));
const root = path.join(work, 'root');
const elf = new Uint8Array(fs.readFileSync(new URL(import.meta.resolve('@armuser/linux/armuser_ffi_musl.elf'))));
let module: WebAssembly.Module;

beforeAll(async () => {
  module = await shippedModule();
  muslRoot(root);
  fs.mkdirSync(path.join(root, 'usr/lib'), { recursive: true });
  fs.copyFileSync(new URL(import.meta.resolve('@armuser/node-api/libnode_api.so')), path.join(root, 'usr/lib/libnode_api.so'));
  fs.copyFileSync(built('node-api-tests/addon.node'), path.join(root, 'addon.node'));
});
afterAll(() => { fs.rmSync(work, { recursive: true, force: true }); });

/* oxlint-disable unicorn/no-thenable -- these add-ons exercise the promise resolution boundary of loadAddon */
describe('top-level add-on exports', () => {
  const env = ['ARMUSER_TEST_EXPORT=armuserTestExport'];
  const written: string[] = [];
  const stdout = (b: Uint8Array) => { written.push(Buffer.from(b).toString()); };
  const load = () => loadAddon(fs.readFileSync(path.join(root, 'addon.node')), { env, stdout });
  afterEach(() => { vi.unstubAllGlobals(); written.length = 0; });

  test('loadAddon rejects an inherited then method and closes the guest before rejection', async () => {
    const then = vi.fn((resolve: (v: number) => void) => resolve(42));
    vi.stubGlobal('armuserTestExport', Object.create({ then }));
    await expect(load()).rejects.toMatchObject({ code: 'ERR_ARMUSER_STATE' });
    expect(then).not.toHaveBeenCalled();
    expect(written.join('')).toBe('exports closed\n');
  });

  test('loadAddon closes without invoking a then getter', async () => {
    const get = vi.fn(() => { throw new Error('then getter ran'); });
    vi.stubGlobal('armuserTestExport', Object.defineProperty({}, 'then', { get }));
    await expect(load()).rejects.toMatchObject({ code: 'ERR_ARMUSER_STATE' });
    expect(get).not.toHaveBeenCalled();
    expect(written.join('')).toBe('exports closed\n');
  });

  test.each([
    ['a top-level promise', Promise.resolve(42)],
    ['a proxy supplying a then method', new Proxy({}, { get: (_, key) => key === 'then' ? (resolve: (v: number) => void) => resolve(42) : undefined })],
  ])('loadAddon closes and rejects %s', async (_, exports) => {
    vi.stubGlobal('armuserTestExport', exports);
    await expect(load()).rejects.toMatchObject({ code: 'ERR_ARMUSER_STATE' });
    expect(written.join('')).toBe('exports closed\n');
  });

  test('a non-callable then data property preserves identity and unload', async () => {
    const exports = { then: 42 };
    vi.stubGlobal('armuserTestExport', exports);
    expect(await load()).toBe(exports);
    unloadAddon(exports);
    expect(written.join('')).toBe('exports closed\n');
  });

  test('each guest returning the same exports object can be unloaded', async () => {
    const exports = {};
    vi.stubGlobal('armuserTestExport', exports);
    const addon = fs.readFileSync(path.join(root, 'addon.node'));
    const closed: string[] = [];
    for (const owner of ['first', 'second']) {
      expect(await loadAddon(addon, { env, stdout: () => closed.push(owner) })).toBe(exports);
    }
    unloadAddon(exports);
    expect(closed).toEqual(['second']);
    unloadAddon(exports);
    expect(closed).toEqual(['second', 'first']);
    expect(() => unloadAddon(exports)).toThrow(TypeError);
  });

  test('unloading the preceding guest still works when a cleanup hook calls back into unloadAddon', async () => {
    const exports = {};
    vi.stubGlobal('armuserTestExport', exports);
    const addon = fs.readFileSync(path.join(root, 'addon.node'));
    const firstClosed = vi.fn();
    expect(await loadAddon(addon, { env, stdout: firstClosed })).toBe(exports);
    expect(await loadAddon(addon, { env, stdout: () => unloadAddon(exports) })).toBe(exports);
    unloadAddon(exports);
    expect(firstClosed).toHaveBeenCalledOnce();
    expect(() => unloadAddon(exports)).toThrow(TypeError);
  });

  test('synchronous require returns a promise export itself', async () => {
    const exports = Promise.resolve(42);
    vi.stubGlobal('armuserTestExport', exports);
    const guest = await start({ module, fingerprint: moduleFingerprint, elf, env, host: hostFactory('memory', root)({ stdout }) });
    try {
      expect(guest.require('/addon.node')).toBe(exports);
    } finally {
      guest.close();
    }
    expect(written.join('')).toBe('exports closed\n');
  });
});
/* oxlint-enable unicorn/no-thenable */

describe.each(HOST_KINDS)('on the %s host', (kind) => {
  // What the add-on wrote to its standard output, and the exceptions that nothing caught.
  let written: string[], uncaught: unknown[];
  const said = () => written.join('');
  const options = () => ({ module, fingerprint: moduleFingerprint, host: hostFactory(kind, root)({ stdout: (b) => written.push(Buffer.from(b).toString()) }) });
  const open = () => start({ ...options(), elf, memoryBytes: 64 << 20, onUncaught: (e) => uncaught.push(e) });
  // A timer queued now runs after the timers that were queued before it.
  const afterTimers = () => new Promise((resolve) => setTimeout(resolve, 0));
  let node: NodeApiGuest;
  beforeEach(async () => { written = []; uncaught = []; node = await open(); });
  afterEach(() => { node.close(); });

  describe('the functions of an add-on', () => {
    // The exports of an add-on are what it makes them.
    let x: any;
    beforeEach(() => { x = node.require('/addon.node'); });

    test('answer a string', () => {
      expect(x.hello()).toBe('hello from arm64');
    });

    test('add numbers', () => {
      expect(x.add(1.5, 2.25)).toBe(3.75);
    });

    test('make an object', () => {
      expect(x.makeObject()).toEqual({ answer: 42 });
    });

    test('pass a UTF-8 string through guest memory both ways', () => {
      expect(x.upper('grüße, wörld')).toBe('GRüßE, WöRLD');
    });

    test('call the JavaScript functions they are given, which call them in turn', () => {
      expect(x.callBack((v: number) => x.add(v, x.callBack((w: string) => x.upper(w).length, 'abc')), 10)).toBe(13);
    });

    test('throw a TypeError with a code for a wrong call', () => {
      expect(() => x.add(1)).toThrow(expect.objectContaining({ name: 'TypeError', code: 'ERR_ARGS', message: expect.stringMatching(/two numbers/) }));
    });

    test('pass on the exception of a callback as the same object', () => {
      const mine = new Error('from the callback');
      let thrown: unknown;
      try { x.callBack(() => { throw mine; }, 0); } catch (e) { thrown = e; }
      expect(thrown).toBe(mine);
    });

    test('work after an exception', () => {
      expect(() => x.callBack(() => { throw new Error('x'); }, 0)).toThrow();
      expect(x.add(2, 2)).toBe(4);
    });

    test('make a class whose instances wrap a native object', () => {
      const c = new x.Counter(5);
      expect([c.increment(), c.value]).toEqual([6, 6]);
    });

    test('make instances of their class', () => {
      expect(new x.Counter(5)).toBeInstanceOf(x.Counter);
    });

    test('read the bytes of a typed array of JavaScript', () => {
      expect(x.sum(Uint8Array.of(1, 2, 3, 250))).toBe(256);
    });

    test('return a typed array', () => {
      expect([...x.fill(5)]).toEqual([0, 1, 2, 3, 4]);
    });

    test('read what JavaScript wrote into a typed array they made, after the call that made it returned', () => {
      const made: Uint8Array = x.fill(4);
      made.set([9, 9, 9, 9]);
      expect(x.sum(made)).toBe(36);
    });
  });

  test('each require registers the add-on again: new exports', () => {
    expect(node.require('/addon.node')).not.toBe(node.require('/addon.node'));
  });

  test('each require registers the add-on again: new classes', () => {
    const [a, b] = [node.require('/addon.node'), node.require('/addon.node')];
    expect(a.Counter).not.toBe(b.Counter);
  });

  test('each require registers the add-on again: working classes', () => {
    node.require('/addon.node');
    expect(new (node.require('/addon.node').Counter)(1).increment()).toBe(2);
  });

  describe('a Node-API function the entry does not have', () => {
    let x: { uvLoop(): void; hello(): string };
    beforeEach(() => { x = node.require('/addon.node'); });

    test('stops the call by its name', () => {
      expect(() => x.uvLoop()).toThrow(expect.objectContaining({ constructor: NodeApiUnimplemented, message: expect.stringMatching(/napi_get_uv_event_loop is not implemented/) }));
    });

    test('ends the guest: every later call throws', () => {
      expect(() => x.uvLoop()).toThrow();
      expect(() => x.hello()).toThrow(expect.objectContaining({ name: 'GuestEnded' }));
    });
  });

  describe('a thread of the add-on that calls JavaScript through a thread-safe function', () => {
    let seen: number[];
    beforeEach(() => {
      seen = [];
      node.require('/addon.node').startThread((i: number) => seen.push(i), 5);
    });

    test('leaves work pending while the function is not released', () => {
      expect(node.pending()).toBe(true);
    });

    test('calls it in order when the embedder pumps', async () => {
      await node.pump();
      expect(seen).toEqual([0, 1, 2, 3, 4]);
    });

    test('leaves no work pending once it did', async () => {
      await node.pump();
      expect(node.pending()).toBe(false);
    });
  });

  describe('a Buffer over memory of the add-on', () => {
    test('has its finalizer run at close()', () => {
      node.require('/addon.node').externalBuffer();
      expect(said()).toBe('');
      node.close();
      expect(said()).toBe('external buffer finalized\n');
    });
  });

  describe('a thread-safe function with calls still queued', () => {
    const items = 'tsfn finalized\nitem 0 without env\nitem 1 without env\n';

    test('hands each call to call_js_cb with no env after its finalizer when it is aborted', async () => {
      const f = vi.fn();
      node.require('/addon.node').abortItems(f, 2);
      await node.pump();
      expect(said()).toBe(items);
    });

    test('calls the function for none of them when it is aborted', async () => {
      const f = vi.fn();
      node.require('/addon.node').abortItems(f, 2);
      await node.pump();
      expect(f).not.toHaveBeenCalled();
    });

    test('hands each call to call_js_cb with no env after its finalizer at close()', () => {
      // The thread of the add-on queues its calls when the guest steps, and nothing delivers them before close() ends the guest.
      node.require('/addon.node').startThread(vi.fn(), 2);
      node.guest.step();
      node.close();
      expect(said()).toBe(items);
    });
  });

  describe('an async work', () => {
    test('runs its two functions when the embedder pumps', async () => {
      node.require('/addon.node').queueWork();
      await node.pump();
      expect(said()).toBe('work executed\nwork completed\n');
    });

    test('does not run on a guest that close() ended first', async () => {
      node.require('/addon.node').queueWork();
      node.close();
      expect(node.pending()).toBe(false);
      node.close();
      await afterTimers();
      expect([said(), uncaught]).toEqual(['', []]);
    });
  });

  describe('a string made from Latin-1 bytes', () => {
    test('can have a million bytes', () => {
      expect(node.require('/addon.node').latin1(1000000)).toHaveLength(1000000);
    });

    test('keeps the bytes 0x80 to 0x9f as those code points', () => {
      expect([...node.require('/addon.node').latin1(32)].map((c) => c.charCodeAt(0))).toEqual(Array.from({ length: 32 }, (_, i) => 0x80 + i));
    });
  });

  test('a call of a thread-safe function leaves the last error of napi_get_last_error_info unchanged', () => {
    expect(node.require('/addon.node').lastErrorAfterTsfnCall(() => {})).toBe(6);   // napi_number_expected, of the call before
  });

  describe('a snapshot', () => {
    let snapshot: NodeApiSnapshot;
    beforeEach(() => {
      node.load('/addon.node');
      snapshot = node.snapshot();
    });

    test('holds the add-on loaded and not registered: it restores in a new instance', async () => {
      const again = await restore({ ...options(), snapshot });
      try {
        const x = again.require('/addon.node');
        expect(x.callBack((v: number) => x.add(v, 1), 41)).toBe(42);
      } finally { again.close(); }
    });

    test('is refused once an add-on was registered', () => {
      node.require('/addon.node');
      expect(() => node.snapshot()).toThrow(expect.objectContaining({ code: 'ERR_ARMUSER_STATE' }));
    });

    test('is not restored with another format', async () => {
      await expect(restore({ ...options(), snapshot: { ...snapshot, format: 0 as never } })).rejects.toMatchObject({ code: 'ERR_ARMUSER_FORMAT' });
    });
  });

  // The snapshot of a guest process of ffi, of a Session and of the entry are three kinds, and each restore refuses the other two by the format.
  describe('a snapshot of another kind', () => {
    const kinds = {
      entry: (n: NodeApiGuest) => n.snapshot(),
      process: (n: NodeApiGuest) => n.guest.snapshot(),
      session: (n: NodeApiGuest) => n.guest.snapshot().session,
    };
    const restorers = {
      entry: (snapshot: never) => restore({ ...options(), snapshot }),
      process: (snapshot: never) => ffi.restore({ ...options(), snapshot }),
      session: (snapshot: never) => restoreSession({ ...options(), snapshot }),
    };
    const pairs = [['entry', 'process'], ['entry', 'session'], ['process', 'entry'], ['process', 'session'], ['session', 'entry'], ['session', 'process']] as const;

    test.each(pairs)('of the %s is refused by the restore of the %s', async (kindOfSnapshot, restorer) => {
      const snapshot = kinds[kindOfSnapshot as keyof typeof kinds](node);
      await expect(restorers[restorer as keyof typeof restorers](snapshot as never)).rejects.toMatchObject({ code: 'ERR_ARMUSER_FORMAT' });
    });
  });
});
