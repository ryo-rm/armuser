// @armuser/node-api itself: the smallest add-on (guests/addon.c) loaded into a guest and called from JavaScript, and the contracts of the entry: registrations, the errors
// that end the guest, threads and pump(), and snapshots. The node_api_tests_build fixture builds the add-on for AArch64 Linux with musl.
import { describe, expect, vi } from 'vitest';
import { loadAddon, NodeApiUnimplemented, restore, start, unloadAddon, type NodeApiGuest } from '@armuser/node-api';
import { restore as restoreSession } from '@armuser/linux';
import { nodeHost } from '@armuser/linux/host-node';
import * as ffi from '@armuser/linux/ffi';
import { HOST_KINDS } from '../../../tests/support/hosts.ts';
import { entryTest as test } from './fixtures.ts';

test('starting descriptors reject occupied guest slots', async ({ module, elf, root }) => {
  using host = nodeHost({ root });
  await expect(start({ module, elf, host, fds: [[1, 7]] })).rejects.toMatchObject({ code: 'EEXIST' });
});

test('the guest exposes its controlling terminal', async ({ module, elf, root }) => {
  using host = nodeHost({ root });
  using node = await start({ module, elf, host, stdioPty: { rows: 24, columns: 80 } });
  const master = node.guest.ptyMaster!, t = master.getattr();
  expect(t.c_ospeed).toBe(38400);
  master.setattr({ ...t, c_lflag: 0 });
  expect(master.getattr().c_lflag).toBe(0);
});

/* oxlint-disable unicorn/no-thenable -- these add-ons exercise the promise resolution boundary of loadAddon */
describe('top-level add-on exports', () => {
  test('loadAddon rejects an inherited then method and closes the guest before rejection', async ({ stubExport, load, written }) => {
    const then = vi.fn((resolve: (v: number) => void) => resolve(42));
    stubExport(Object.create({ then }));
    await expect(load()).rejects.toMatchObject({ code: 'ERR_ARMUSER_STATE' });
    expect(then).not.toHaveBeenCalled();
    expect(written.join('')).toBe('exports closed\n');
  });

  test('loadAddon closes without invoking a then getter', async ({ stubExport, load, written }) => {
    const get = vi.fn(() => { throw new Error('then getter ran'); });
    stubExport(Object.defineProperty({}, 'then', { get }));
    await expect(load()).rejects.toMatchObject({ code: 'ERR_ARMUSER_STATE' });
    expect(get).not.toHaveBeenCalled();
    expect(written.join('')).toBe('exports closed\n');
  });

  test.for([
    ['a top-level promise', Promise.resolve(42)],
    ['a proxy supplying a then method', new Proxy({}, { get: (_, key) => key === 'then' ? (resolve: (v: number) => void) => resolve(42) : undefined })],
  ])('loadAddon closes and rejects %s', async ([, exports], { stubExport, load, written }) => {
    stubExport(exports);
    await expect(load()).rejects.toMatchObject({ code: 'ERR_ARMUSER_STATE' });
    expect(written.join('')).toBe('exports closed\n');
  });

  test('a non-callable then data property preserves identity and unload', async ({ stubExport, load, written }) => {
    const exports = { then: 42 };
    stubExport(exports);
    expect(await load()).toBe(exports);
    unloadAddon(exports);
    expect(written.join('')).toBe('exports closed\n');
  });

  test('each guest returning the same exports object can be unloaded', async ({ stubExport, entryAddon, env }) => {
    const exports = {};
    stubExport(exports);
    const closed: string[] = [];
    for (const owner of ['first', 'second']) {
      expect(await loadAddon(entryAddon, { env, stdout: () => closed.push(owner) })).toBe(exports);
    }
    unloadAddon(exports);
    expect(closed).toEqual(['second']);
    unloadAddon(exports);
    expect(closed).toEqual(['second', 'first']);
    expect(() => unloadAddon(exports)).toThrow(TypeError);
  });

  test('unloading the preceding guest still works when a cleanup hook calls back into unloadAddon', async ({ stubExport, entryAddon, env }) => {
    const exports = {};
    stubExport(exports);
    const firstClosed = vi.fn();
    expect(await loadAddon(entryAddon, { env, stdout: firstClosed })).toBe(exports);
    expect(await loadAddon(entryAddon, { env, stdout: () => unloadAddon(exports) })).toBe(exports);
    unloadAddon(exports);
    expect(firstClosed).toHaveBeenCalledOnce();
    expect(() => unloadAddon(exports)).toThrow(TypeError);
  });

  test('synchronous require returns a promise export itself', async ({ stubExport, options, elf, env, written }) => {
    const exports = Promise.resolve(42);
    stubExport(exports);
    const guest = await start({ ...options(), elf, env });
    {
      using node = guest;
      expect(node.require('/addon.node')).toBe(exports);
    }
    expect(guest.guest.closed).toBe(true);
    guest[Symbol.dispose]();
    guest.close();
    expect(written.join('')).toBe('exports closed\n');
  });
});
/* oxlint-enable unicorn/no-thenable */

describe.each(HOST_KINDS)('on the %s host', (kind) => {
  test.override('hostKind', kind);
  // A timer queued now runs after the timers that were queued before it.
  const afterTimers = () => new Promise((resolve) => setTimeout(resolve, 0));
  describe('the functions of an add-on', () => {
    test('answer a string', ({ addonExports: x }) => {
      expect(x.hello()).toBe('hello from arm64');
    });

    test('add numbers', ({ addonExports: x }) => {
      expect(x.add(1.5, 2.25)).toBe(3.75);
    });

    test('make an object', ({ addonExports: x }) => {
      expect(x.makeObject()).toEqual({ answer: 42 });
    });

    test('pass a UTF-8 string through guest memory both ways', ({ addonExports: x }) => {
      expect(x.upper('grüße, wörld')).toBe('GRüßE, WöRLD');
    });

    test('call the JavaScript functions they are given, which call them in turn', ({ addonExports: x }) => {
      expect(x.callBack((v: number) => x.add(v, x.callBack((w: string) => x.upper(w).length, 'abc')), 10)).toBe(13);
    });

    test('throw a TypeError with a code for a wrong call', ({ addonExports: x }) => {
      expect(() => x.add(1)).toThrow(expect.objectContaining({ name: 'TypeError', code: 'ERR_ARGS', message: expect.stringMatching(/two numbers/) }));
    });

    test('pass on the exception of a callback as the same object', ({ addonExports: x }) => {
      const mine = new Error('from the callback');
      let thrown: unknown;
      try { x.callBack(() => { throw mine; }, 0); } catch (e) { thrown = e; }
      expect(thrown).toBe(mine);
    });

    test('work after an exception', ({ addonExports: x }) => {
      expect(() => x.callBack(() => { throw new Error('x'); }, 0)).toThrow();
      expect(x.add(2, 2)).toBe(4);
    });

    test('make a class whose instances wrap a native object', ({ addonExports: x }) => {
      const c = new x.Counter(5);
      expect([c.increment(), c.value]).toEqual([6, 6]);
    });

    test('make instances of their class', ({ addonExports: x }) => {
      expect(new x.Counter(5)).toBeInstanceOf(x.Counter);
    });

    test('read the bytes of a typed array of JavaScript', ({ addonExports: x }) => {
      expect(x.sum(Uint8Array.of(1, 2, 3, 250))).toBe(256);
    });

    test('return a typed array', ({ addonExports: x }) => {
      expect([...x.fill(5)]).toEqual([0, 1, 2, 3, 4]);
    });

    test('read what JavaScript wrote into a typed array they made, after the call that made it returned', ({ addonExports: x }) => {
      const made: Uint8Array = x.fill(4);
      made.set([9, 9, 9, 9]);
      expect(x.sum(made)).toBe(36);
    });
  });

  test('each require registers the add-on again: new exports', ({ node }) => {
    expect(node.require('/addon.node')).not.toBe(node.require('/addon.node'));
  });

  test('each require registers the add-on again: new classes', ({ node }) => {
    const [a, b] = [node.require('/addon.node'), node.require('/addon.node')];
    expect(a.Counter).not.toBe(b.Counter);
  });

  test('each require registers the add-on again: working classes', ({ node }) => {
    node.require('/addon.node');
    expect(new (node.require('/addon.node').Counter)(1).increment()).toBe(2);
  });

  describe('a Node-API function the entry does not have', () => {
    test('stops the call by its name', ({ addonExports: x }) => {
      expect(() => x.uvLoop()).toThrow(expect.objectContaining({ constructor: NodeApiUnimplemented, message: expect.stringMatching(/napi_get_uv_event_loop is not implemented/) }));
    });

    test('ends the guest: every later call throws', ({ addonExports: x }) => {
      expect(() => x.uvLoop()).toThrow();
      expect(() => x.hello()).toThrow(expect.objectContaining({ name: 'GuestEnded' }));
    });
  });

  describe('a thread of the add-on that calls JavaScript through a thread-safe function', () => {
    test('leaves work pending while the function is not released', ({ thread }) => {
      expect(thread.node.pending()).toBe(true);
    });

    test('calls it in order when the embedder pumps', async ({ thread }) => {
      await thread.node.pump();
      expect(thread.seen).toEqual([0, 1, 2, 3, 4]);
    });

    test('leaves no work pending once it did', async ({ thread }) => {
      await thread.node.pump();
      expect(thread.node.pending()).toBe(false);
    });
  });

  describe('a Buffer over memory of the add-on', () => {
    test('has its finalizer run at close()', ({ node, written }) => {
      node.require('/addon.node').externalBuffer();
      expect(written.join('')).toBe('');
      node.close();
      expect(written.join('')).toBe('external buffer finalized\n');
    });
  });

  describe('a thread-safe function with calls still queued', () => {
    const items = 'tsfn finalized\nitem 0 without env\nitem 1 without env\n';

    test('hands each call to call_js_cb with no env after its finalizer when it is aborted', async ({ node, written }) => {
      const f = vi.fn();
      node.require('/addon.node').abortItems(f, 2);
      await node.pump();
      expect(written.join('')).toBe(items);
    });

    test('calls the function for none of them when it is aborted', async ({ node }) => {
      const f = vi.fn();
      node.require('/addon.node').abortItems(f, 2);
      await node.pump();
      expect(f).not.toHaveBeenCalled();
    });

    test('hands each call to call_js_cb with no env after its finalizer at close()', ({ node, written }) => {
      // The thread of the add-on queues its calls when the guest steps, and nothing delivers them before close() ends the guest.
      node.require('/addon.node').startThread(vi.fn(), 2);
      node.guest.step();
      node.close();
      expect(written.join('')).toBe(items);
    });
  });

  describe('an async work', () => {
    test('runs its two functions when the embedder pumps', async ({ node, written }) => {
      node.require('/addon.node').queueWork();
      await node.pump();
      expect(written.join('')).toBe('work executed\nwork completed\n');
    });

    test('does not run on a guest that close() ended first', async ({ node, written, uncaught }) => {
      node.require('/addon.node').queueWork();
      node.close();
      expect(node.pending()).toBe(false);
      node.close();
      await afterTimers();
      expect([written.join(''), uncaught]).toEqual(['', []]);
    });
  });

  describe('a string made from Latin-1 bytes', () => {
    test('can have a million bytes', ({ node }) => {
      expect(node.require('/addon.node').latin1(1000000)).toHaveLength(1000000);
    });

    test('keeps the bytes 0x80 to 0x9f as those code points', ({ node }) => {
      expect([...node.require('/addon.node').latin1(32)].map((c) => c.charCodeAt(0))).toEqual(Array.from({ length: 32 }, (_, i) => 0x80 + i));
    });
  });

  test('a call of a thread-safe function leaves the last error of napi_get_last_error_info unchanged', ({ node }) => {
    expect(node.require('/addon.node').lastErrorAfterTsfnCall(() => {})).toBe(6);   // napi_number_expected, of the call before
  });

  describe('a snapshot', () => {
    test('holds the add-on loaded and not registered: it restores in a new instance', async ({ options, saved }) => {
      using again = await restore({ ...options(), snapshot: saved.snapshot });
      const x = again.require('/addon.node');
      expect(x.callBack((v: number) => x.add(v, 1), 41)).toBe(42);
    });

    test('is refused once an add-on was registered', ({ saved }) => {
      saved.node.require('/addon.node');
      expect(() => saved.node.snapshot()).toThrow(expect.objectContaining({ code: 'ERR_ARMUSER_STATE' }));
    });

    test('is not restored with another format', async ({ options, saved }) => {
      await expect(restore({ ...options(), snapshot: { ...saved.snapshot, format: 0 as never } })).rejects.toMatchObject({ code: 'ERR_ARMUSER_FORMAT' });
    });
  });

  // The snapshot of a guest process of ffi, of a Session and of the entry are three kinds, and each restore refuses the other two by the format.
  describe('a snapshot of another kind', () => {
    const kinds = {
      entry: (n: NodeApiGuest) => n.snapshot(),
      process: (n: NodeApiGuest) => n.guest.snapshot(),
      session: (n: NodeApiGuest) => n.guest.snapshot().session,
    };
    const pairs = [['entry', 'process'], ['entry', 'session'], ['process', 'entry'], ['process', 'session'], ['session', 'entry'], ['session', 'process']] as const;

    test.for(pairs)('of the %s is refused by the restore of the %s', async ([kindOfSnapshot, restorer], { options, node }) => {
      const restorers = {
        entry: (snapshot: never) => restore({ ...options(), snapshot }),
        process: (snapshot: never) => ffi.restore({ ...options(), snapshot }),
        session: (snapshot: never) => restoreSession({ ...options(), snapshot }),
      };
      const snapshot = kinds[kindOfSnapshot](node);
      await expect(restorers[restorer](snapshot as never)).rejects.toMatchObject({ code: 'ERR_ARMUSER_FORMAT' });
    });
  });
});
