// @armuser/node-api: a Node add-on (a `.node` file built for arm64 Linux with musl) loaded into a guest and called from JavaScript as require() of it would
// give, for runtimes that cannot load native code. The declarations and the contract of each name are the doc comments of its exports.
//
// The add-on is machine code in the guest of @armuser/linux/ffi. It leaves the Node-API functions undefined, for the program that loads it to supply: here
// libnode_api.so (built from src/node-api/node_api.S, which tools/gen_node_api.ts generates from the Node-API headers) supplies them, each as a jump through a table that
// is filled with callbacks of @armuser/linux/ffi. A callback is the JavaScript side of the function (src/node-api/functions.ts): a napi_value is an index into a
// table of the values JavaScript has handed to the guest, and a function of the add-on is a function of JavaScript that calls into the guest.
import { ArmuserError } from '@armuser/linux';
import type { SnapshotOptions } from '@armuser/linux';
import type { GuestEnded, GuestMemory, GuestProcess, Library, GuestSnapshot, StartOptions as FfiStartOptions, Type } from '@armuser/linux/ffi';
import * as ffi from '@armuser/linux/ffi';
import { NodeApi, NodeApiUnimplemented, NodeApiFatalError } from './node-api/functions.js';
import type { FunctionInfo } from './node-api/functions.js';

export interface StartOptions extends FfiStartOptions {
  /** Called with each Node-API function the add-on calls and the status it got: for tests and reports. */
  trace?: ((name: string, status: number) => void) | null;
  /**
   * Where an exception goes that no JavaScript caller waits for (a callback of a thread-safe function that threw, napi_fatal_exception). Default:
   * thrown from a microtask.
   */
  onUncaught?: ((error: unknown) => void) | null;
  /** @internal Set by loadAddon: the guest steps itself while a thread-safe function is alive (NodeApi.drive). */
  selfDriving?: boolean;
}

/**
 * The add-ons of one guest.
 *
 * The root of the host holds what @armuser/linux/ffi needs (the dynamic linker and the C library of the stand-in, which are musl's), NODE_API_LIBRARY, the
 * add-ons, and the shared libraries they name.
 *
 * Calls. A function of an add-on is a synchronous JavaScript function. It runs on the one thread of the guest that runs JavaScript's calls and returns
 * when the add-on has; an exception it throws (napi_throw) is thrown to the caller as node would.
 *
 * Errors. What @armuser/linux/ffi says ends the guest ends it here: a fault, an exit, a signal, a synchronous call that would have to wait, and a Node-API
 * function that is not implemented (NodeApiUnimplemented) or napi_fatal_error (NodeApiFatalError). The call throws, and so does every later one.
 *
 * Threads. Threads that an add-on starts run while a call is in progress and in step(), and at no other time. For an add-on that uses them
 * (napi_create_threadsafe_function called from its threads) the embedder calls pump() from its loop, or steps the guest itself: the calls of the
 * threads are queued and run on the JavaScript side one at a time, in the order they were made, when JavaScript is not inside a call of the add-on.
 * napi_create_async_work does not need the embedder to do anything: its `execute` runs on the guest's one thread after the call that queued it has
 * returned (in a timer of the runtime), not in parallel with JavaScript, and its `complete` right after it. A thread-safe function whose queue
 * is bounded and full answers napi_queue_full to a blocking call too, because a guest thread cannot wait for JavaScript.
 *
 * Snapshots. snapshot() holds the guest with every add-on loaded by load() (and the libraries they name) and initialised by their constructors,
 * and nothing registered: JavaScript values cannot be in a snapshot, so it throws an ArmuserError (ERR_ARMUSER_STATE) once require() has been called. restore() goes on from it in a new
 * instance of the same build of the module, in any isolate: what the snapshot cannot hold (the callbacks that answer the Node-API calls, the
 * table of them) is made again by restore() itself, and require() registers the add-ons as it would after start(). What an add-on computes at its
 * first call is therefore still to compute after a restore.
 *
 * Teardown. close() runs what node runs when an environment ends: the cleanup hooks of each add-on in reverse order, the finalizers that did not
 * run, the finalizer of each instance data, then flushes the guest's standard streams and frees the guest.
 *
 * Limits (what cannot be as in Node, by design):
 *  - Finalizers run after the JavaScript runtime collected the object and told (FinalizationRegistry), or at close(): not synchronously inside a
 *    collection, and a runtime without FinalizationRegistry never tells. A finalizer that Node would run in the tick of a global.gc() runs later.
 *  - JavaScript memory is not guest memory. A buffer or an ArrayBuffer whose address an add-on asks for has a copy in the guest, copied in when the
 *    address is asked for and copied back when the call that asked returns to JavaScript: both sides see the same bytes at the boundaries of a call,
 *    not while the add-on runs. node_api_create_external_string_* and napi_create_external_arraybuffer/_buffer copy their bytes (the string
 *    functions report copied = true and call the finalizer at once).
 *  - napi_adjust_external_memory only sums what it was given. There is no libuv: napi_get_uv_event_loop and the functions of uv.h are not answered.
 *  - No async_hooks: napi_async_init, napi_make_callback and the callback scopes make no async resource, and do not run the tick queue.
 *  - napi_fatal_error ends the guest and throws; it does not abort the process.
 */
export interface NodeApiGuest extends Disposable {
  /** The process of @armuser/linux/ffi that holds the add-ons. */
  readonly guest: GuestProcess;
  /** dlopen of an add-on and of what it names, and its constructors: nothing is registered. Loading a path twice is loading it once. */
  load(path: string): void;
  /**
   * What require() of the add-on at `path` of the root gives: its exports object. Each call registers the add-on again (node's process.dlopen of a
   * file does too): a new environment, its init function called with a new exports object. Loads the add-on first if it is not loaded. Throws what
   * the add-on threw, or an Error whose message is "Module has no declared entry point." for a library that registers nothing.
   * Also throws an Error with Node's message ("'PATH' requires Node-API version N, but this version of Node.js only supports version 10 add-ons.")
   * when the add-on declares (node_api_module_get_api_version_v1) a version above 10 that is not NAPI_VERSION_EXPERIMENTAL.
   */
  require(path: string): any;
  /** Whether something waits to run on the JavaScript side: queued finalizers, work and calls from threads, a thread-safe function that is not unref'd. */
  pending(): boolean;
  /**
   * Steps the guest and runs what its threads queued until nothing is left to run: no queued call, no thread that can run, and every thread that waits
   * waits with no deadline. With `until`, until it returns true. Rejects after `timeoutMs` (default 60000) of it.
   */
  pump(options?: { until?: () => boolean; timeoutMs?: number }): Promise<void>;
  /** The guest with its add-ons loaded, when no call is in progress; only the plain module has one. Throws an ArmuserError (ERR_ARMUSER_STATE) once require() was called. */
  snapshot(options?: SnapshotOptions): NodeApiSnapshot;
  /** Runs teardown and frees the guest. Each outstanding Node-API deferred rejects with an ArmuserError (ERR_ARMUSER_STATE). A promise already resolved to a thenable continues to follow it. */
  close(): void;
  /** Calls `close()` at scope exit. */
  [Symbol.dispose](): void;
}

/** What snapshot() returns and restore() takes. Plain data. */
export interface NodeApiSnapshot {
  format: typeof SNAPSHOT_FORMAT;
  guest: unknown;
  nextId: number;
  addons: { path: string; registered: number }[];
}

export { NodeApiUnimplemented, NodeApiFatalError };
/** Where the root of the host holds libnode_api.so, the library that exports the Node-API functions to an add-on (@armuser/node-api/libnode_api.so). */
export const NODE_API_LIBRARY = '/usr/lib/libnode_api.so';
/** The name of the format of `NodeApiGuest.snapshot()`, for good: a restore of a snapshot of another kind (of `@armuser/linux` or `@armuser/linux/ffi`) is refused at this name. */
export const SNAPSHOT_FORMAT = 'node-api-1';
// The newest Node-API version of the pinned release (NODE_API_SUPPORTED_VERSION_MAX of node_version.h).
const SUPPORTED_API_VERSION = 10;
// NAPI_VERSION_EXPERIMENTAL: an add-on built against the experimental headers is taken whatever the release.
const EXPERIMENTAL_API_VERSION = 2147483647;

const TYPES: Record<string, Type> = { p: 'pointer', i: 'i32', u: 'u32', l: 'i64', L: 'u64', z: 'usize', d: 'f64', b: 'bool', v: 'void' };
interface Lib { path: string; library: Library | null; registered: number }
// The functions of the library in the order of its table: armu_node_api_info is a u32 count, a u32 length, then `name NUL signature NUL` for each.
function readInfo(mem: GuestMemory, at: number): FunctionInfo[] {
  const count = mem.getUint32(at), bytes = mem.read(at + 8, mem.getUint32(at + 4)), text = new TextDecoder().decode(bytes).split('\0'), out: FunctionInfo[] = [];
  for (let i = 0; i < count; i++) {
    const [parameters, result] = text[2 * i + 1].split('>');
    out.push({ name: text[2 * i], definition: result === undefined ? null : { parameters: [...parameters].map((c) => TYPES[c]), result: TYPES[result] } });
  }
  return out;
}

class NodeApiGuestImpl implements NodeApiGuest {
  declare readonly guest: GuestProcess;
  /** @internal */ declare api: NodeApi;
  /** @internal */ table: number;
  /** @internal */ libs: Map<string, Lib>;
  /** @internal */ registrations: number;
  /** @internal */
  constructor(guest: GuestProcess, api: NodeApi, table: number) {
    Object.assign(this, { guest, api });
    this.table = table;
    this.libs = new Map();   // path -> { path, library, registered }
    this.registrations = 0;
  }
  load(path: string): void { this.#load(path); }
  #load(path: string): Lib {
    if (this.libs.has(path)) return this.libs.get(path)!;
    const lib: Lib = { path, library: null, registered: 0 };
    // An add-on that calls napi_module_register calls it from a constructor that dlopen runs.
    this.api.constructing = lib;
    try {
      lib.library = this.guest.dlopen(path);
    } finally {
      this.api.constructing = null;
    }
    this.libs.set(path, lib);
    return lib;
  }
  require(path: string): any {
    const lib = this.#load(path), { api } = this;
    const declared = lib.library!.dlsym('node_api_module_get_api_version_v1');
    const apiVersion = declared ? api.fn({ parameters: [], result: 'i32' }, declared)() : null;
    if (apiVersion !== null && apiVersion !== EXPERIMENTAL_API_VERSION && apiVersion > SUPPORTED_API_VERSION) {
      throw new Error(`'${path}' requires Node-API version ${apiVersion}, but this version of Node.js only supports version ${SUPPORTED_API_VERSION} add-ons.`);
    }
    const env = api.newEnv(path);
    env.registered = lib.registered;
    if (apiVersion !== null) env.apiVersion = apiVersion;
    this.registrations++;
    return api.register(env, lib.library!.dlsym('napi_register_module_v1'));
  }
  pending(): boolean { return this.api.hasWork(); }
  async pump(options?: { until?: () => boolean; timeoutMs?: number }): Promise<void> { return this.api.pump(options); }
  snapshot(options?: SnapshotOptions): NodeApiSnapshot {
    if (this.registrations) throw new ArmuserError('ERR_ARMUSER_STATE', `snapshot(): ${this.registrations} registration${this.registrations === 1 ? '' : 's'} made: JavaScript values are not in a snapshot, so take it before require()`);
    return { format: SNAPSHOT_FORMAT, guest: this.guest.snapshot(options), nextId: this.api.nextId, addons: [...this.libs.values()].map((l) => ({ path: l.path, registered: l.registered })) };
  }
  [Symbol.dispose](): void { this.close(); }
  close(): void {
    const api = this.api;
    if (api.tornDown) return;
    api.tornDown = true;
    api.queue.length = 0;
    try {
      api.teardown();
    } finally {
      try {
        this.guest.close();
      } finally {
        api.rejectDeferreds(new ArmuserError('ERR_ARMUSER_STATE', 'the guest was closed'));
      }
    }
  }
}

async function open(guest: GuestProcess, { snapshot = null, trace = null, onUncaught = null, selfDriving = false }: { snapshot?: NodeApiSnapshot | null; trace?: StartOptions['trace']; onUncaught?: StartOptions['onUncaught']; selfDriving?: boolean }): Promise<NodeApiGuest> {
  try {
    const library = guest.dlopen(NODE_API_LIBRARY, {}, { global: true });
    const table = library.dlsym('armu_node_api_table'), infoAt = library.dlsym('armu_node_api_info');
    if (table === 0 || infoAt === 0) throw new Error(`${NODE_API_LIBRARY} is not the library of @armuser/node-api`);
    const info = readInfo(guest.memory, infoAt), api = new NodeApi(guest, info, { trace, onUncaught, selfDriving }), node = new NodeApiGuestImpl(guest, api, table);
    // A function whose declaration was not understood is given no callback: an add-on that calls it ends, by the address.
    if (snapshot) {
      // The table of the restored guest holds the addresses of the callbacks of the guest that was snapshotted: each is made again where it was.
      const at = guest.memory.readArray(BigUint64Array, table, info.length);
      info.forEach((f, i) => { if (f.definition) guest.callback(f.definition, api.callbackOf(i, f.definition), { pointer: Number(at[i]) }); });
      // The ids the guest still holds name nothing here, and no new id may equal one of them.
      api.nextId = snapshot.nextId;
      for (const a of snapshot.addons) node.libs.set(a.path, { path: a.path, library: guest.dlopen(a.path), registered: a.registered });
    } else {
      guest.memory.write(table, BigUint64Array.from(info, (f, i) => BigInt(f.definition ? guest.callback(f.definition, api.callbackOf(i, f.definition)).pointer : 0)));
    }
    return node;
  } catch (e) {
    guest.close();
    throw e;
  }
}

/**
 * @armuser/node-api: a Node add-on (a `.node` file built for arm64 Linux with musl) loaded into a guest and called from JavaScript as require() of it
 * would give, for runtimes that cannot load native code (workers, browsers) and for add-ons that must run the same everywhere. The add-on's machine
 * code runs in a process of the Linux layer (@armuser/linux/ffi); its Node-API calls are answered by JavaScript.
 *
 * Starts the guest (@armuser/linux/ffi start()) with the library of the Node-API functions in its root.
 */
export function start(options: StartOptions): Promise<NodeApiGuest>;
export async function start({ trace = null, onUncaught = null, selfDriving = false, ...options }: StartOptions): Promise<NodeApiGuest> {
  return open(await ffi.start(options), { trace, onUncaught, selfDriving });
}

/** Goes on from a snapshot in a new instance of the same build of the module. Rejects with an ArmuserError (ERR_ARMUSER_FORMAT) for what `NodeApiGuest.snapshot()` did not return. */
export function restore(options: Omit<StartOptions, 'elf' | 'stdioPty' | 'fds'> & { snapshot: NodeApiSnapshot }): Promise<NodeApiGuest>;
export async function restore({ snapshot, trace = null, onUncaught = null, ...options }: Omit<StartOptions, 'elf' | 'stdioPty' | 'fds'> & { snapshot: NodeApiSnapshot }): Promise<NodeApiGuest> {
  if (snapshot?.format !== SNAPSHOT_FORMAT) throw new ArmuserError('ERR_ARMUSER_FORMAT', `restore(): not a snapshot of @armuser/node-api (format ${snapshot?.format})`);
  return open(await ffi.restore({ ...options, snapshot: snapshot.guest as GuestSnapshot }), { snapshot, trace, onUncaught });
}
export type { GuestEnded };
