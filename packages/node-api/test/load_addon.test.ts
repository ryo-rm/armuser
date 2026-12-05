// loadAddon on Node: the add-on's bytes in, its exports out, and nothing else for the caller to do.
import fs from 'node:fs';
import { afterAll, describe, expect, test } from 'vitest';
import { loadAddon, start, unloadAddon } from '@armuser/node-api';
import { MemoryFs, memoryHost } from '@armuser/linux/host-memory';
import { built } from '../../../tests/support/built.ts';
import { ARGON2_OPTIONS, argon2Addon, argon2Expected, clockAddon, remove, testInstanceData } from './addons.ts';

afterAll(remove);

const code = (promise: Promise<unknown>): Promise<unknown> => promise.then(() => undefined, (e: { code?: string }) => e.code);
const read = (name: string): Buffer => fs.readFileSync(built(name));

describe('@node-rs/argon2, an add-on as npm publishes it', { timeout: 120000 }, () => {
  test('hashSync gives the hash that the host\'s own Argon2 gives', async () => {
    const argon2 = await loadAddon(argon2Addon());
    try {
      expect(argon2.hashSync('correct horse', ARGON2_OPTIONS)).toBe(argon2Expected('correct horse'));
    } finally {
      unloadAddon(argon2);
    }
  });

  test('the promise forms settle with no call of pump', async () => {
    const argon2 = await loadAddon(argon2Addon());
    try {
      const hash = await argon2.hash('correct horse', ARGON2_OPTIONS);
      expect(hash).toBe(argon2Expected('correct horse'));
      await expect(argon2.verify(hash, 'correct horse')).resolves.toBe(true);
      await expect(argon2.verify(hash, 'wrong horse')).resolves.toBe(false);
    } finally {
      unloadAddon(argon2);
    }
  });

  test('the bytes may be an ArrayBuffer or any view of one', async () => {
    const bytes = argon2Addon();
    const copy = bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength) as ArrayBuffer;
    const argon2 = await loadAddon(copy);
    try {
      expect(argon2.hashSync('x', ARGON2_OPTIONS)).toBe(argon2Expected('x'));
    } finally {
      unloadAddon(argon2);
    }
  });
});

// Node's own test add-on of instance data starts a thread that calls a thread-safe function: its callbacks run on the JavaScript side when the guest is stepped,
// which the embedder of `start` does by pump(). The caller of loadAddon steps nothing, so they must arrive alone.
describe('a thread-safe function that a thread of the add-on calls', { timeout: 60000 }, () => {
  test('settles with no call of pump', async () => {
    const { addon, library } = testInstanceData();
    const instance = await loadAddon(addon, { files: { '/usr/lib/libuv_threads.so': library } });
    try {
      const calls: string[] = [];
      const finalized = new Promise<string>((resolve) => { instance.testThreadsafeFunction(() => calls.push('call'), () => resolve('finalized')); });
      const outcome = await Promise.race([finalized, new Promise<string>((resolve) => setTimeout(() => resolve('nothing arrived in 20 s'), 20000))]);
      expect([outcome, calls]).toEqual(['finalized', ['call']]);
    } finally {
      unloadAddon(instance);
    }
  });
});

// onUncaught: where an exception goes that no JavaScript caller waits for, here a callback of a thread-safe function that threw, called from the thread of the add-on.
describe('an exception of a callback that a thread of the add-on calls', { timeout: 60000 }, () => {
  const thrown = new Error('thrown by the callback');
  const run = async (options: { onUncaught?: (error: unknown) => void }): Promise<void> => {
    const { addon, library } = testInstanceData();
    const instance = await loadAddon(addon, { files: { '/usr/lib/libuv_threads.so': library }, ...options });
    try {
      await new Promise<void>((resolve) => { instance.testThreadsafeFunction(() => { throw thrown; }, () => resolve()); });
    } finally {
      unloadAddon(instance);
    }
  };

  test('reaches onUncaught', async () => {
    const uncaught: unknown[] = [];
    await run({ onUncaught: (e) => uncaught.push(e) });
    expect(uncaught).toEqual([thrown]);
  });

  test('without onUncaught is thrown from a microtask, an uncaught exception of the process', async () => {
    // The runner of the tests listens for uncaughtException and fails the run: its listeners step aside while this one looks.
    const saved = process.listeners('uncaughtException'), seen: unknown[] = [];
    process.removeAllListeners('uncaughtException');
    process.on('uncaughtException', (e) => seen.push(e));
    try {
      await run({});
      await new Promise((resolve) => setTimeout(resolve, 50));
    } finally {
      process.removeAllListeners('uncaughtException');
      for (const listener of saved) process.on('uncaughtException', listener);
    }
    expect(seen).toEqual([thrown]);
  });
});

// The guest of start is the lower entry, which gives control: nothing steps it but the caller. Its root is built here by hand, as rootOf of src/loader.ts builds the root of loadAddon, so that the control does not depend on loadAddon.
describe('the same add-on in a guest of start', { timeout: 60000 }, () => {
  test('gets no callback of its thread until the caller steps the guest, and pump() then delivers it', async () => {
    const { addon, library } = testInstanceData();
    const dist = (name: string): Uint8Array => new Uint8Array(fs.readFileSync(new URL(`../dist/${name}`, import.meta.url)));
    const files = new MemoryFs();
    for (const dir of ['/lib', '/usr', '/usr/lib']) files.add(dir, 'dir');
    files.add('/lib/ld-musl-aarch64.so.1', 'file', { bytes: dist('ld-musl-aarch64.so.1.bin'), mode: 0o755 });
    files.add('/lib/libc.musl-aarch64.so.1', 'link', { target: 'ld-musl-aarch64.so.1' });
    files.add('/usr/lib/libnode_api.so', 'file', { bytes: dist('libnode_api.so.bin'), mode: 0o755 });
    files.add('/usr/lib/libuv_threads.so', 'file', { bytes: library, mode: 0o755 });
    files.add('/addon.node', 'file', { bytes: addon, mode: 0o755 });
    const node = await start({ module: new Uint8Array(fs.readFileSync(new URL(import.meta.resolve('@armuser/linux/armuser_linux.wasm')))), elf: dist('armuser_ffi_musl.elf.bin'), host: memoryHost({ fs: files }) });
    try {
      const instance = node.require('/addon.node');
      let finalized = false;
      instance.testThreadsafeFunction(() => {}, () => { finalized = true; });
      await new Promise((resolve) => setTimeout(resolve, 1000));
      expect(finalized).toBe(false);
      await node.pump({ until: () => finalized, timeoutMs: 20000 });
      expect(finalized).toBe(true);
    } finally {
      node.close();
    }
  });
});

describe('the clock of the add-on', { timeout: 60000 }, () => {
  // The realtime clock is the runtime's at each reading, so a guest that is kept reads the time of the day it is asked, not the time it was loaded.
  test('is the clock of the runtime and goes on with it', async () => {
    const clock = await loadAddon(clockAddon());
    try {
      const first = clock.now();
      expect(Math.abs(first - Date.now())).toBeLessThan(2000);
      await new Promise((resolve) => setTimeout(resolve, 1500));
      expect(clock.now() - first).toBeGreaterThanOrEqual(1400);
      expect(Math.abs(clock.now() - Date.now())).toBeLessThan(2000);
    } finally {
      unloadAddon(clock);
    }
  });
});

describe('the options that reach the guest', { timeout: 60000 }, () => {
  // env, stdout and stderr of loadAddon: an add-on reads a string of its environment and writes to its descriptors 1 and 2, and each arrives.
  test('env is the environment of the guest, and stdout and stderr receive what it writes to 1 and 2', async () => {
    const out: string[] = [], err: string[] = [], text = new TextDecoder();
    const clock = await loadAddon(clockAddon(), { env: ['ARMUSER_TEST=from the options'], stdout: (chunk) => out.push(text.decode(chunk)), stderr: (chunk) => err.push(text.decode(chunk)) });
    try {
      expect(clock.env('ARMUSER_TEST')).toBe('from the options');
      clock.say('to stdout', 1);
      clock.say('to stderr', 2);
    } finally {
      unloadAddon(clock);
    }
    expect([out.join(''), err.join('')]).toEqual(['to stdout', 'to stderr']);
  });
});

describe('files', { timeout: 60000 }, () => {
  // libffi_lib.so of build/guests names libffi_dep.so and registers nothing: an add-on with nothing to register is refused after its libraries were found.
  test('a library the add-on names is found at /usr/lib in the files, and without it loadAddon says which one is missing', async () => {
    const lib = read('libffi_lib.so');
    await expect(loadAddon(lib)).rejects.toThrow("options.files['/usr/lib/libffi_dep.so']");
    await expect(loadAddon(lib, { files: { '/usr/lib/libffi_dep.so': read('libffi_dep.so') } })).rejects.toThrow('Module has no declared entry point.');
  });

  test('a path that the root holds already is an ArmuserError (ERR_ARMUSER_STATE)', async () => {
    await expect(code(loadAddon(read('libffi_lib.so'), { files: { '/addon.node': new Uint8Array(1) } }))).resolves.toBe('ERR_ARMUSER_STATE');
  });

  test('a path that is not absolute is a TypeError', async () => {
    await expect(loadAddon(read('libffi_lib.so'), { files: { 'usr/lib/libffi_dep.so': read('libffi_dep.so') } })).rejects.toThrow(TypeError);
  });
});

describe('what is refused', { timeout: 60000 }, () => {
  test.each([
    ['text', new TextEncoder().encode('not an add-on')],
    ['no bytes', new Uint8Array(0)],
    ['a ustar archive', Object.assign(new Uint8Array(1024), { 257: 0x75, 258: 0x73, 259: 0x74, 260: 0x61, 261: 0x72 })],
  ])('%s is ERR_ARMUSER_FORMAT', async (_, bytes) => {
    await expect(code(loadAddon(bytes))).resolves.toBe('ERR_ARMUSER_FORMAT');
  });

  test('a value that is not bytes is ERR_ARMUSER_FORMAT', async () => {
    await expect(code(loadAddon('/path/to/addon.node' as unknown as ArrayBuffer))).resolves.toBe('ERR_ARMUSER_FORMAT');
  });

  test('a memoryBytes too small for the add-on fails with the linker\'s text and the memoryBytes in force', async () => {
    await expect(loadAddon(argon2Addon(), { memoryBytes: 2 << 20 })).rejects.toThrow(/Out of memory.*memoryBytes 2097152/s);
  });

  test('a memoryBytes that is not a multiple of 1 MiB is a RangeError of the loader', async () => {
    await expect(loadAddon(argon2Addon(), { memoryBytes: 1000 })).rejects.toThrow(RangeError);
  });
});

describe('unloadAddon', { timeout: 120000 }, () => {
  test('rejects every outstanding deferred even if a promise has a throwing species', async () => {
    const argon2 = await loadAddon(argon2Addon());
    const first: Promise<string> = argon2.hash('first', ARGON2_OPTIONS);
    const observed = code(first);
    Object.defineProperty(first, 'constructor', { value: { get [Symbol.species]() { throw new Error('species'); } } });
    const second = code(argon2.hash('second', ARGON2_OPTIONS));
    unloadAddon(argon2);
    expect(await Promise.all([observed, second])).toEqual(['ERR_ARMUSER_STATE', 'ERR_ARMUSER_STATE']);
  });

  test('a resolved deferred follows the promise it adopted after unload', async () => {
    const addon = await loadAddon(read('node-api-tests/js-native-api/test_promise/test_promise.node'));
    const source = Promise.withResolvers<number>();
    const adopted: Promise<number> = addon.createPromise();
    addon.concludeCurrentPromise(source.promise, true);
    unloadAddon(addon);
    source.resolve(42);
    await expect(adopted).resolves.toBe(42);
  });

  test('rejects pending work when its guest closes', async () => {
    const argon2 = await loadAddon(argon2Addon());
    const finished = argon2.hash('correct horse', ARGON2_OPTIONS);
    await finished;
    // Discarding a promise before unloading must not raise an unhandled rejection in Node.
    void argon2.hash('discarded', ARGON2_OPTIONS);
    const pending = argon2.hash('pending', ARGON2_OPTIONS);
    unloadAddon(argon2);
    await expect(pending).rejects.toMatchObject({ code: 'ERR_ARMUSER_STATE' });
    await expect(finished).resolves.toBe(argon2Expected('correct horse'));
    await new Promise((resolve) => setTimeout(resolve, 0));
  });

  test('ends the guest: a function of the exports then throws, and a second call is a TypeError', async () => {
    const argon2 = await loadAddon(argon2Addon());
    expect(argon2.hashSync('x', ARGON2_OPTIONS)).toBe(argon2Expected('x'));
    unloadAddon(argon2);
    expect(() => argon2.hashSync('x', ARGON2_OPTIONS)).toThrow();
    expect(() => unloadAddon(argon2)).toThrow(/not the exports of a loaded add-on/);
  });

  test.each([
    ['an object that loadAddon did not return', {}],
    ['a string', 'argon2'],
    ['undefined', undefined],
  ])('of %s is a TypeError', (_, value) => {
    expect(() => unloadAddon(value as object)).toThrow(/not the exports of a loaded add-on/);
  });
});
