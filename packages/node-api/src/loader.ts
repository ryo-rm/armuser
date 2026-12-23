// loadAddon: the highest entry of @armuser/node-api, written on start() of node-api.ts. The two entries of the package (index.ts for workers and bundlers, index.node.ts for Node)
// differ in how they find the files that the package ships (the parts below), and bind this code to them.
import { ArmuserError } from '@armuser/linux';
import type { ModuleSource } from '@armuser/linux';
import { MemoryFs, memoryHost } from '@armuser/linux/host-memory';
import { missingLibraries } from './needed.js';
import { NODE_API_LIBRARY, start } from './node-api.js';
import type { NodeApiGuest } from './node-api.js';

/** What the package ships and loadAddon needs to start a guest: the module of @armuser/linux, musl's dynamic linker, libnode_api.so and the stand-in program. */
export interface Parts {
  module: ModuleSource;
  /** The fingerprint of `module`, for a compiled module (a worker's import), which cannot be hashed. */
  fingerprint?: string;
  elf: Uint8Array;
  libc: Uint8Array;
  nodeApi: Uint8Array;
}

/** What `loadAddon` takes besides the add-on. */
export interface LoadAddonOptions {
  /**
   * Files of the guest by absolute path: a shared library the add-on names, at /usr/lib/NAME (where the dynamic linker looks), and any data file the add-on
   * opens, anywhere. Directories are made as needed. A library that the add-on needs (DT_NEEDED), or one of `files` does, and that neither this package ships (the C library, libnode_api.so) nor
   * `files` holds is an ArmuserError (ERR_ARMUSER_STATE) that names every such library as its path in `files`; the dynamic linker looks in /lib, /usr/local/lib and /usr/lib. A path the guest's root holds already (/addon.node, /lib/ld-musl-aarch64.so.1, /usr/lib/libnode_api.so) is an
   * ArmuserError (ERR_ARMUSER_STATE); a path that is not absolute is a TypeError.
   */
  files?: Record<string, ArrayBuffer | ArrayBufferView>;
  /** Guest memory in bytes, a multiple of 1048576, as `memoryBytes` of `start` of @armuser/linux. Default 67108864. */
  memoryBytes?: number;
  /** Environment strings of the guest (`NAME=value`). Default: none. */
  env?: string[];
  /** What the add-on writes to its standard output and standard error. Default: discarded. */
  stdout?: (chunk: Uint8Array) => void;
  stderr?: (chunk: Uint8Array) => void;
  /** As `StartOptions.onUncaught` of `start`. */
  onUncaught?: ((error: unknown) => void) | null;
}

const ADDON = '/addon.node';
const guests = new WeakMap<object, NodeApiGuest[]>();

const bytesOf = (value: unknown): Uint8Array | null => (value instanceof ArrayBuffer ? new Uint8Array(value) : ArrayBuffer.isView(value) ? new Uint8Array(value.buffer, value.byteOffset, value.byteLength) : null);
const isElf = (bytes: Uint8Array): boolean => bytes.length > 4 && bytes[0] === 0x7f && bytes[1] === 0x45 && bytes[2] === 0x4c && bytes[3] === 0x46;
const isObject = (value: unknown): value is object => (typeof value === 'object' && value !== null) || typeof value === 'function';

// A promise reads then when it resolves. An accessor could change its answer between our check and that read.
function needsSynchronousRequire(exports: object): boolean {
  const seen = new Set<object>();
  for (let proto: object | null = exports; proto !== null; proto = Reflect.getPrototypeOf(proto)) {
    if (seen.has(proto)) return true; // A Proxy can report itself as its prototype.
    seen.add(proto);
    const property = Reflect.getOwnPropertyDescriptor(proto, 'then');
    if (property && !Object.hasOwn(property, 'value')) return true;
    if (property) break;
  }
  return typeof Reflect.get(exports, 'then') === 'function';
}

// The root of the guest in memory: musl's dynamic linker and its other name, libnode_api.so, the add-on, and the files.
function rootOf(parts: Parts, addon: Uint8Array, files: Record<string, ArrayBuffer | ArrayBufferView>): MemoryFs {
  const fs = new MemoryFs(), dirs = new Set(['']);
  const file = (path: string, bytes: Uint8Array): void => {
    const names = path.split('/').slice(1);
    for (let i = 1; i < names.length; i++) {
      const dir = `/${names.slice(0, i).join('/')}`;
      if (!dirs.has(dir)) { fs.add(dir, 'dir'); dirs.add(dir); }
    }
    fs.add(path, 'file', { bytes, mode: isElf(bytes) ? 0o755 : 0o644 });
  };
  file('/lib/ld-musl-aarch64.so.1', parts.libc);
  fs.add('/lib/libc.musl-aarch64.so.1', 'link', { target: 'ld-musl-aarch64.so.1' });
  file(NODE_API_LIBRARY, parts.nodeApi);
  file(ADDON, addon);
  for (const [path, value] of Object.entries(files)) {
    const bytes = bytesOf(value);
    if (!path.startsWith('/') || path.endsWith('/') || path.split('/').some((n, i) => i > 0 && (n === '' || n === '.' || n === '..'))) throw new TypeError(`loadAddon(): files: ${JSON.stringify(path)} is not an absolute path of a file`);
    if (bytes === null) throw new TypeError(`loadAddon(): files: ${path} is not an ArrayBuffer or a view of one`);
    file(path, bytes);
  }
  return fs;
}

/** loadAddon of an entry, with the parts that the entry finds. */
export async function loadAddonWith(parts: () => Promise<Parts>, addon: ArrayBuffer | ArrayBufferView, options: LoadAddonOptions = {}): Promise<any> {
  const bytes = bytesOf(addon);
  if (bytes === null || !isElf(bytes)) throw new ArmuserError('ERR_ARMUSER_FORMAT', 'loadAddon(): the bytes are not a .node file (an ELF file)');
  if (bytes[4] === 1) throw new ArmuserError('ERR_ARMUSER_UNIMPL', 'loadAddon(): ELF32 Node-API add-ons are unsupported');
  const { files = {}, memoryBytes, env, stdout, stderr, onUncaught } = options, p = await parts();
  // The clock is the runtime's at each reading: a guest that is kept for a long time must not see the time of the day it was loaded.
  const root = rootOf(p, bytes, files);
  // The libraries the add-on needs and the root lacks are named all at once, before a guest starts, not one by one as the dynamic linker meets them.
  const missing = missingLibraries(bytes, new Map(Object.entries(files).map(([path, value]) => [path, bytesOf(value)!])), env);
  if (missing.length > 0) {
    const list = missing.map(({ path, by }) => `options.files['${path}'] (needed by ${by})`).join(', ');
    throw new ArmuserError('ERR_ARMUSER_STATE', `loadAddon(): the add-on needs ${missing.length === 1 ? 'a library' : 'libraries'} that the root does not hold: pass ${missing.length === 1 ? 'it' : 'them'} in files, as ${list}`);
  }
  const host = memoryHost({ fs: root, stdout, stderr, realtimeNs: () => BigInt(Date.now()) * 1000000n });
  const node = await start({ module: p.module, fingerprint: p.fingerprint, elf: p.elf, host, env, memoryBytes, onUncaught, selfDriving: true });
  let exports: any;
  try {
    exports = node.require(ADDON);
    if (isObject(exports)) {
      if (needsSynchronousRequire(exports)) throw new ArmuserError('ERR_ARMUSER_STATE', 'loadAddon(): exports with a then method or accessor require synchronous NodeApiGuest.require()');
      const owners = guests.get(exports);
      if (owners) owners.push(node);
      else guests.set(exports, [node]);
    }
  } catch (e) {
    node.close();
    if (e instanceof Error && /Out of memory/.test(e.message)) throw new Error(`${e.message} (memoryBytes ${memoryBytes ?? 67108864}: the guest has no more memory for the add-on and its libraries; give loadAddon more)`, { cause: e });
    throw e;
  }
  return exports;
}

/**
 * Ends the guest behind what `loadAddon` returned: the teardown of `NodeApiGuest.close()` (the cleanup hooks and the finalizers of the add-on run, its
 * streams are flushed). Each outstanding Node-API deferred rejects with an ArmuserError (ERR_ARMUSER_STATE). A promise already resolved to a thenable continues
 * to follow it. A function of the closed guest then throws. If several loads return the same exports object, call unloadAddon once for each load.
 * Each call closes the most recently loaded guest that still owns the object. The exports object
 * is the key: an add-on whose exports are not an object or a function (a string, a number) cannot be named here, and its guest lives until the process or the
 * isolate ends. A value that `loadAddon` did not return, and exports that were unloaded already, are a TypeError.
 */
export function unloadAddon(exports: object): void {
  const owners = isObject(exports) ? guests.get(exports) : undefined;
  if (!owners) throw new TypeError('unloadAddon(): the value is not the exports of a loaded add-on: loadAddon did not return it, or it was unloaded already');
  const guest = owners.pop()!;
  if (owners.length === 0) guests.delete(exports);
  guest.close();
}
